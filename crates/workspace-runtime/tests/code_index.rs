use git_engine::GitEnvironmentPolicy;
use git_fixtures::{commit_files, commit_index, test_signature};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::engine::{CODE_INDEX_SEGMENTS, DEFAULT_COMMIT_LIMITS, Engine, RecordKey, WriteSet};
use workspace_runtime::code_index::{CodeIndexReport, CodeIndexService, CodeSearchReport};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const LIMIT: u32 = 10;

struct Fixture {
    root: tempfile::TempDir,
    path: PathBuf,
    repo: git2::Repository,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("repository");
        let repo = git2::Repository::init(&path).unwrap();
        let scope = Arc::new(RepositoryScope::default());
        let identity = repository_identity_from_directory(&path).unwrap();
        scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
        let scheduler = GitScheduler::new(Default::default()).unwrap();
        Self { root, path, repo, scope, scheduler }
    }

    async fn read(&self, operation: ReadOperation) -> ReadResult {
        let service = CodeIndexService::new(self.root.path().join("data"));
        execute_read(
            Arc::clone(&self.scope),
            &self.scheduler,
            ReadServices { code_index: Some(Arc::new(service)), ..Default::default() },
            self.path.clone(),
            operation,
            None,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap()
    }

    async fn build(&self) -> CodeIndexReport {
        self.read(ReadOperation::CodeIndexBuild {}).await.into_code_index_build().unwrap()
    }

    async fn search(&self, query: &str) -> CodeSearchReport {
        let operation = ReadOperation::CodeSearch { query: query.to_owned(), limit: LIMIT };
        self.read(operation).await.into_code_search().unwrap()
    }

    async fn paths(&self, query: &str) -> Vec<String> {
        self.search(query).await.hits.into_iter().map(|hit| hit.path).collect()
    }
}

#[tokio::test]
async fn only_new_blobs_are_indexed_and_a_rename_keeps_the_index() {
    let fixture = Fixture::new();
    let files = [("a.rs", "fn alpha() {}\n"), ("b.rs", "fn beta() {}\n"), ("c.md", "gamma\n")];
    commit_files(&fixture.repo, &files, &test_signature());
    assert!(!fixture.search("alpha").await.complete);
    assert_eq!(fixture.build().await.indexed as usize, files.len());
    assert!(fixture.search("alpha").await.complete);

    std::fs::rename(fixture.path.join("a.rs"), fixture.path.join("moved.rs")).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(Path::new("a.rs")).unwrap();
    index.add_path(Path::new("moved.rs")).unwrap();
    index.write().unwrap();
    commit_index(&fixture.repo, "rename", &test_signature());
    assert_eq!(fixture.paths("alpha").await, ["moved.rs"]);
    assert_eq!(fixture.build().await, CodeIndexReport::default());

    commit_files(&fixture.repo, &[("b.rs", "fn delta() {}\n")], &test_signature());
    assert_eq!(fixture.build().await.indexed, 1);
    assert_eq!(fixture.paths("delta").await, ["b.rs"]);
    assert!(fixture.paths("beta").await.is_empty());
}

#[tokio::test]
async fn secret_ignored_vendored_and_generated_files_are_never_found() {
    let fixture = Fixture::new();
    let token = format!("const T: &str = \"ghp_{}\"; // walnut\n", "a".repeat(36));
    let key = format!(
        "var key = []byte(`-----BEGIN RSA PRIVATE KEY-----\n{}walnut\n-----END RSA PRIVATE KEY-----`)\n",
        "QUJD\n".repeat(120)
    );
    let key_hunk = format!("+{}\n walnut\n", "MIIEvQIBADANBg9q".repeat(4));
    let files = [
        (".gitignore", "private/\n"),
        (".env", "WALNUT=1\n"),
        ("deploy/server.pem", "walnut\n"),
        ("private/notes.txt", "private walnut\n"),
        ("token.rs", token.as_str()),
        ("key.go", key.as_str()),
        ("app.properties", "walnut.password=correcthorse\n"),
        ("cloud.sh", "export API_KEY=correcthorse # walnut\n"),
        ("cloud.ini", "aws_secret_access_key = aK7MDENG9x ; walnut\n"),
        ("cloud.yaml", "secret: \"correcthorse\" # walnut\n"),
        ("key.diff", key_hunk.as_str()),
        ("types.rs", "struct A { secret: SecretKey, api_key: Option<String> } // walnut\n"),
        ("open.txt", "walnut tree\n"),
        ("private/open.txt", "walnut tree\n"),
        ("vendor/theirs.txt", "vendored walnut\n"),
        ("vendor/ours.txt", "walnut of ours\n"),
        ("built.txt", "built walnut\n"),
        ("header.txt", "@generated walnut\n"),
        (".gitattributes", "built.txt linguist-generated\nvendor/ours.txt -linguist-vendored\n"),
    ];
    commit_files(&fixture.repo, &files, &test_signature());
    fixture.build().await;
    let report = fixture.search("walnut").await;
    assert!(report.complete);
    let mut paths: Vec<&str> = report.hits.iter().map(|hit| hit.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["open.txt", "types.rs", "vendor/ours.txt"]);
}

#[tokio::test]
async fn an_unreadable_index_is_rebuilt() {
    let fixture = Fixture::new();
    commit_files(&fixture.repo, &[("a.rs", "fn alpha() {}\n")], &test_signature());
    fixture.build().await;
    let path = fixture.root.path().join("data").join(store::CODE_INDEX_FILE_NAME);
    let engine = Engine::open_rebuildable(&path, DEFAULT_COMMIT_LIMITS).unwrap();
    let mut writes = WriteSet::new();
    writes.delete_prefix(&CODE_INDEX_SEGMENTS, &RecordKey::new()).unwrap();
    engine.submit(writes).unwrap().wait().unwrap();
    engine.close().unwrap();

    assert_eq!(fixture.search("alpha").await, CodeSearchReport::default());
    assert_eq!(fixture.build().await.indexed, 1);
    assert_eq!(fixture.paths("alpha").await, ["a.rs"]);
}

#[tokio::test]
async fn a_definition_ranks_before_files_that_mention_it() {
    let fixture = Fixture::new();
    let filler = "fn other_name(value: usize) -> usize { value + 1 }\n".repeat(6);
    let mention = format!("{filler}fn caller() {{ load_commit_graph(); }}\n");
    let definition = format!("{filler}fn load_commit_graph() -> usize {{ 1 }}\n");
    let files = [
        ("caller.rs", mention.as_str()),
        ("graph.rs", definition.as_str()),
        ("readme.md", "how to install\n"),
    ];
    commit_files(&fixture.repo, &files, &test_signature());
    fixture.build().await;
    assert_eq!(fixture.paths("commit graph").await, ["graph.rs", "caller.rs"]);
    assert_eq!(fixture.paths("loadCommitGraph").await, ["graph.rs", "caller.rs"]);
}
