use engine_git::GitEnvironmentPolicy;
use git_fixtures::{commit_files, commit_index, test_signature};
use shared_errors::Result;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::EmbeddingModel;
use store::engine::{CODE_INDEX_SEGMENTS, DEFAULT_COMMIT_LIMITS, Engine, RecordKey, WriteSet};
use workspace_runtime::code_index::{
    CodeIndexReport, CodeIndexService, CodeMeaning, CodeSearchReport, MeaningAccess,
    holds_config_secret, is_secret_path, secret_lines,
};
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
        self.read_with(service, operation).await
    }

    async fn read_with(&self, service: CodeIndexService, operation: ReadOperation) -> ReadResult {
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

#[test]
fn named_secret_shapes_are_kept_back() {
    let account = format!("{}Ab9==", "aK7MDENG".repeat(10));
    let connection = format!(
        "x = \"DefaultEndpointsProtocol=https;AccountName=a;AccountKey={account};EndpointSuffix=b\""
    );
    let lines = [
        "client_secret: AbcdefGhijkLmnop",
        "client_secret: AbcdefGhijkLmnop # rotated",
        "refresh_token=correcthorsebattery",
        "grant=x&refresh_token=correcthorsebattery&next=1",
        connection.as_str(),
        "secret: \"correcthorse\"",
        "password: Secret123",
    ];
    for line in lines {
        assert_eq!(secret_lines(&[line]), [true], "{line}");
    }
}

#[test]
fn environment_names_for_passwords_and_tokens_are_kept_back() {
    for line in [
        "DB_PASS=correcthorse",
        "-DB_PASS=correcthorse",
        "export TOKEN=correcthorse # walnut",
        "+DEPLOY_TOKEN=\"correcthorse\"",
        "SMTP_PWD='hunter2'",
        "KEY_PASSPHRASE=correcthorse",
        "      DB_PASS: hunter2",
        "  \"DB_PASS\": \"hunter2\",",
    ] {
        assert_eq!(secret_lines(&[line]), [true], "{line}");
    }
    for line in [
        "DB_PASS=",
        "DB_PASS=$OTHER_PASS",
        "DB_PASS=\"$OTHER_PASS\"",
        "TOKEN=\"$GITHUB_TOKEN\"",
        "TOKEN=\"${GITHUB_TOKEN}\"",
        "PWD=\"$(pwd)\"",
        "COMPASS=northwards",
        "--- PASS: TestLogin1 (0.00s)",
        "const END_TOKEN: &str = \"finished\";",
        "END_TOKEN = \"finished\"",
        "token=next_token,",
    ] {
        assert_eq!(secret_lines(&[line]), [false], "{line}");
    }
}

#[test]
fn lower_case_names_count_only_in_configuration_files() {
    for line in ["db_pass: hunter2", "+token = \"walnut42\"", "spring.mail.pwd=hunter2"] {
        for path in ["deploy/app.yaml", "app.toml", ".env.example"] {
            assert!(holds_config_secret(path, &[line]), "{path}: {line}");
        }
        assert!(!holds_config_secret("src/lexer.rs", &[line]), "{line}");
        assert_eq!(secret_lines(&[line]), [false], "{line}");
    }
    for line in [
        "token: ${{ secrets.DEPLOY_TOKEN_2 }}",
        "token = \"$TOKEN_2\"",
        "id-token: write",
        "max_token: 128000",
        "pwd: /home/app1",
        "bypass: release2",
    ] {
        assert!(!holds_config_secret("app.yaml", &[line]), "{line}");
    }
}

#[test]
fn a_typed_constant_is_kept_back_only_when_its_value_looks_like_a_secret() {
    let secrets = [
        "const API_KEY: &str = \"aK7MDENG9xQz4LwT\";",
        "const API_KEY: &'static str = \"9f86d081884c7d65\";",
        "+pub const CLIENT_SECRET: std::string::String = \"q8Zx/K7m+N9x==\";",
        "const ACCESS_KEY: &[u8] = b\"aKqPzWmRtYxB\";",
        "  apiKey: string = 'JBSWY3DPEHPK3PXP';",
        "const API_KEY: &str = \"550e8400-e29b-41d4-a716-446655440000\";",
        "const DB_PASSWORD: &str = \"hunter2\";",
        "const ENDPOINT: &str = \"https://app:hidden@db.example.test/\";",
    ];
    for line in secrets {
        assert_eq!(secret_lines(&[line]), [true], "{line}");
    }
    let github = format!("const HEADER: &str = \"ghp_{}\";", "a1B2".repeat(9));
    assert_eq!(secret_lines(&[&github]), [true]);

    let ordinary = [
        "const TOKEN_HEADER: &str = \"Authorization\";",
        "const API_KEY: &str = \"Authorization\";",
        "const API_KEY: &str = \"x-api-key\";",
        "const SECRET: &str = \"settings.account.secret_label\";",
        "const SECRET: &str = \"/run/secrets/signing\";",
        "const PRIVATE_KEY: &str = \"OpenSshEd25519PrivateKey\";",
        "const REDACTED_SECRET: &[u8] = b\"[REDACTED]\";",
        "const PASSWORD: &str = \"password\";",
        "const SECRET: SecretKind = SecretKind::AccessToken;",
        "[(&str, &str); 1] = [(\"npm_config_prefer_offline\", \"true\")];",
        "fn npm_v3_lockfile_walks_hoisted_edges() {",
    ];
    for line in ordinary {
        assert_eq!(secret_lines(&[line]), [false], "{line}");
    }
}

#[test]
fn types_and_translations_are_no_secrets() {
    let lines = [
        "  privateKey: Uint8Array",
        "  secret: Uint8Array",
        "  secret: Uint8Array | undefined",
        "  password: Uint8Array,",
        "  clientSecret: SessionHandle",
        "client_secret: SecretStr",
        "\"secret\": \"Geheimnis\"",
        "\"secret\": \"\u{421}\u{435}\u{43a}\u{440}\u{435}\u{442}\u{43d}\u{44b}\u{439}\"",
        "Secret: JavaScript is used here",
    ];
    for line in lines {
        assert_eq!(secret_lines(&[line]), [false], "{line}");
    }
}

#[test]
fn the_short_last_line_of_a_key_is_kept_back_without_its_first_line() {
    let body = "MIIEvQIBADANBg9q".repeat(4);
    let added = format!("+{body}");
    assert_eq!(secret_lines(&[&body, "q8Zx==", "end"]), [true, true, false]);
    assert_eq!(secret_lines(&[&added, "+q8Zx==", "+fn main() {}"]), [true, true, false]);
    assert_eq!(secret_lines(&["q8Zx=="]), [false]);
}

#[test]
fn a_long_line_without_spaces_is_scanned_once() {
    let line = "secret=(password:(".repeat(20_000);
    let started = std::time::Instant::now();
    assert_eq!(secret_lines(&[&line]), [false]);
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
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

#[test]
fn a_secret_file_under_a_folder_name_that_is_not_utf8_stays_secret() {
    assert!(is_secret_path("git-raw-path:ff2f2e656e76"));
}

struct NothingSent(MeaningAccess);

impl CodeMeaning for NothingSent {
    fn access(&self, _: &str) -> Result<MeaningAccess> {
        Ok(self.0.clone())
    }

    fn vectors(&self, _: &EmbeddingModel, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        panic!("nothing may be sent, yet {} texts were", texts.len())
    }
}

#[tokio::test]
async fn the_switch_off_changes_nothing() {
    let fixture = Fixture::new();
    let files = [("a.rs", "fn alpha() {}\n"), ("b.rs", "fn beta() {}\n")];
    commit_files(&fixture.repo, &files, &test_signature());
    let built = fixture.build().await;
    let plain = fixture.search("alpha").await;

    let service = CodeIndexService::new(fixture.root.path().join("data"))
        .with_meaning(Arc::new(NothingSent(MeaningAccess::Off)));
    let switched = fixture
        .read_with(service, ReadOperation::CodeSearch { query: "alpha".to_owned(), limit: LIMIT });

    assert_eq!(switched.await.into_code_search().unwrap(), plain);
    assert!(!plain.words_only);
    assert_eq!(built.indexed as usize, files.len());
}

#[tokio::test]
async fn without_consent_nothing_is_sent_and_the_search_says_words_only() {
    let fixture = Fixture::new();
    commit_files(&fixture.repo, &[("a.rs", "fn alpha() {}\n")], &test_signature());
    let meaning = Arc::new(NothingSent(MeaningAccess::Withheld));
    let service =
        || CodeIndexService::new(fixture.root.path().join("data")).with_meaning(meaning.clone());
    let built = fixture.read_with(service(), ReadOperation::CodeIndexBuild {}).await;
    assert_eq!(built.into_code_index_build().unwrap().indexed, 1);

    let search = ReadOperation::CodeSearch { query: "alpha".to_owned(), limit: LIMIT };
    let found = fixture.read_with(service(), search).await.into_code_search().unwrap();
    assert!(found.words_only);
    assert_eq!(found.hits.len(), 1);
}
