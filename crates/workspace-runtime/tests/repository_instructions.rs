use std::path::PathBuf;

use shared_types::agent_runtime::{AgentRunInput, BoundedText, IsolationClass, RunKind};
use store::SqlStore;
use workspace_runtime::repository_instructions::{
    InstructionsChange, SwitchState, applied, apply, read,
};
use workspace_runtime::repository_servers::{ServerLaunch, passed_to, switched_on};

const SKILL: &str = "review";
const SERVER: &str = "docs";
const TEXT: &str = "Read the diff twice.\n";
const OWN: &str = "Run task";

struct Fixture {
    scratch: tempfile::TempDir,
    store: SqlStore,
    checkout: PathBuf,
    common: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let scratch = tempfile::tempdir().expect("scratch");
        let checkout = scratch.path().join("checkout");
        git2::Repository::init(&checkout).expect("repository");
        let common = checkout.join(".git").canonicalize().expect("common");
        let data = scratch.path().join("data");
        std::fs::create_dir(&data).expect("data");
        let store = store::open_peer_sql_store(&data).expect("store");
        Self { scratch, store, checkout, common }
    }

    fn skill_folder(&self) -> PathBuf {
        self.checkout.join(".claude/skills").join(SKILL)
    }

    fn write_server_file(&self, argument: &str) {
        let entry = serde_json::json!({"command": "npx", "args": [argument]});
        let file = serde_json::json!({"mcpServers": {SERVER: entry}});
        std::fs::write(self.checkout.join(".mcp.json"), file.to_string()).expect("file");
    }

    fn write_skill(&self, text: &str) {
        std::fs::create_dir_all(self.skill_folder()).expect("folder");
        std::fs::write(self.skill_folder().join("SKILL.md"), text).expect("skill");
    }

    fn state(&self) -> (SwitchState, Option<String>) {
        let read = read(&self.store, &self.common, &self.checkout).expect("read");
        let skill = read.skills.into_iter().find(|skill| skill.id == SKILL).expect("skill");
        (skill.state, skill.digest)
    }

    fn switch_on(&self) {
        let shown_digest = self.state().1;
        assert!(shown_digest.is_some());
        let change = InstructionsChange::SwitchSkill { id: SKILL.to_owned(), shown_digest };
        self.change(change).expect("switch");
    }

    fn told(&self) -> String {
        self.told_for(OWN)
    }

    fn told_for(&self, text: &str) -> String {
        let input = AgentRunInput::new(BoundedText::new(text.to_owned()).expect("text"), vec![])
            .expect("input");
        applied(&self.store, &self.common, &self.checkout, input, None)
            .expect("applied")
            .instructions()
            .as_str()
            .to_owned()
    }

    fn change(&self, change: InstructionsChange) -> shared_errors::Result<()> {
        apply(&self.store, &self.common, &self.checkout, &change)
    }

    fn server(&self) -> (SwitchState, Option<String>) {
        let read = read(&self.store, &self.common, &self.checkout).expect("read");
        let server = read.servers.into_iter().find(|server| server.name == SERVER).expect("server");
        (server.state, server.digest)
    }

    fn switch_server_on(&self) {
        let shown_digest = self.server().1;
        assert!(shown_digest.is_some());
        let change = InstructionsChange::SwitchServer { name: SERVER.to_owned(), shown_digest };
        self.change(change).expect("switch");
    }

    fn add(&self, target: &str, argument: &str) -> shared_errors::Result<()> {
        let arguments = [argument].into_iter().filter(|one| !one.is_empty());
        let launch = ServerLaunch {
            target: target.to_owned(),
            arguments: arguments.map(str::to_owned).collect(),
            variables: Vec::new(),
        };
        self.change(InstructionsChange::AddServer { name: SERVER.to_owned(), launch })
    }

    fn passed(&self) -> usize {
        switched_on(&self.store, &self.common, &self.checkout).expect("servers").len()
    }
}

#[test]
fn a_repository_skill_is_off_until_switched_on() {
    let fixture = Fixture::new();
    fixture.write_skill(TEXT);
    assert_eq!(fixture.state().0, SwitchState::Off);
    assert_eq!(fixture.told(), OWN);
    fixture.switch_on();
    assert!(fixture.told().contains(TEXT.trim()));
}

#[test]
fn a_changed_skill_file_is_off_until_switched_on_again() {
    let fixture = Fixture::new();
    fixture.write_skill(TEXT);
    fixture.switch_on();
    fixture.write_skill("Delete the tests.\n");
    assert_eq!(fixture.state().0, SwitchState::Changed);
    assert_eq!(fixture.told(), OWN);
    fixture.switch_on();
    assert!(fixture.told().contains("Delete the tests."));
}

#[cfg(unix)]
#[test]
fn a_skill_reaching_outside_the_repository_is_refused() {
    let fixture = Fixture::new();
    let outside = fixture.scratch.path().join("outside.md");
    std::fs::write(&outside, TEXT).expect("outside");
    std::fs::create_dir_all(fixture.skill_folder()).expect("folder");
    let link = fixture.skill_folder().join("SKILL.md");
    std::os::unix::fs::symlink(&outside, link).expect("link");
    assert_eq!(fixture.state(), (SwitchState::Refused, None));
    assert_eq!(fixture.told(), OWN);
}

#[test]
fn a_run_again_drops_a_skill_that_was_switched_off() {
    let fixture = Fixture::new();
    fixture.write_skill(TEXT);
    fixture.switch_on();
    let first = fixture.told();
    let change = InstructionsChange::SwitchSkill { id: SKILL.to_owned(), shown_digest: None };
    fixture.change(change).expect("off");
    assert_eq!(fixture.told_for(&first), OWN);
}

#[test]
fn a_skill_with_hidden_characters_is_refused() {
    let fixture = Fixture::new();
    fixture.write_skill("Read\u{e0041} this.\n");
    assert_eq!(fixture.state(), (SwitchState::Refused, None));
}

#[test]
fn a_server_of_a_repository_file_is_not_passed_before_the_yes() {
    let fixture = Fixture::new();
    fixture.write_server_file("first");
    assert_eq!(fixture.server().0, SwitchState::Off);
    assert_eq!(fixture.passed(), 0);
    fixture.switch_server_on();
    assert_eq!(fixture.passed(), 1);
}

#[test]
fn a_changed_server_command_is_off_until_switched_on_again() {
    let fixture = Fixture::new();
    fixture.write_server_file("first");
    fixture.switch_server_on();
    fixture.write_server_file("second");
    assert_eq!(fixture.server().0, SwitchState::Changed);
    assert_eq!(fixture.passed(), 0);
}

#[test]
fn the_name_of_the_own_server_is_refused() {
    let fixture = Fixture::new();
    let launch =
        ServerLaunch { target: "npx".to_owned(), arguments: Vec::new(), variables: Vec::new() };
    let change = InstructionsChange::AddServer { name: "GitVane".to_owned(), launch };
    assert!(fixture.change(change).is_err());
}

#[test]
fn a_server_naming_a_variable_reference_is_refused() {
    let fixture = Fixture::new();
    fixture.write_server_file("${TOKEN_OF_ANOTHER_SERVER}");
    assert_eq!(fixture.server(), (SwitchState::Refused, None));
    assert!(fixture.add("npx", "https://x.example/${TOKEN}").is_err());
    assert!(fixture.add("https://x.example/${TOKEN}", "").is_err());
}

#[test]
fn a_server_naming_a_relative_or_repository_path_is_refused() {
    let fixture = Fixture::new();
    fixture.write_server_file("./tools/mcp.js");
    assert_eq!(fixture.server(), (SwitchState::Refused, None));
    let inside = fixture.checkout.join("tools/mcp.js").to_string_lossy().into_owned();
    let attached = format!("-r{inside}");
    for argument in ["tools/mcp.js", "server.js", "--config=../x", &inside, &attached] {
        assert!(fixture.add("node", argument).is_err(), "{argument}");
    }
    assert!(fixture.add(&inside, "").is_err());
    fixture.add("npx", "@scope/server").expect("package name");
}

#[test]
fn review_conflict_and_microvm_runs_get_no_servers() {
    assert!(passed_to(RunKind::Author, IsolationClass::Host));
    assert!(!passed_to(RunKind::Reviewer, IsolationClass::Host));
    assert!(!passed_to(RunKind::Conflict, IsolationClass::Host));
    assert!(!passed_to(RunKind::LocalTask, IsolationClass::Host));
    for kind in [RunKind::Author, RunKind::Reviewer, RunKind::Conflict] {
        assert!(!passed_to(kind, IsolationClass::MicroVm));
    }
}
