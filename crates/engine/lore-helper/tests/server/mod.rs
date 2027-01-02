use std::cell::Cell;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command};

use engine_lore::{LoreFileContents, LoreRevision, absent_revisions, revision};
use engine_lore_wire::LoreExchange;

use super::*;

const KIT: &str = "GITVANE_LORE_SERVER_KIT";
const ISSUER: &str = "127.0.0.1:41400";
const REPOSITORY: &str = "sample";
const START_LIMIT: Duration = Duration::from_secs(30);
const PATIENCE: (Duration, Duration) = (Duration::from_secs(10), Duration::from_secs(5));
const AT_ONCE: (Duration, Duration) = (DEADLINE, Duration::ZERO);
const ANSWER_LIMIT: Duration = Duration::from_secs(25);
const FLUSHED: Duration = Duration::from_secs(3);
const KILLS: u32 = 20;
const MEGABYTE: usize = 1024 * 1024;
const TLS_HANDSHAKE: u8 = 0x16;
const EXCHANGES: [LoreCall; 3] = [LoreCall::Fetch, LoreCall::Pull, LoreCall::Push];
const ONE_GRANT_FOR_ALL: &str = r#"
[server.auth]
jwt_issuer = "http://127.0.0.1:41400"
jwt_audience = ["lore"]
permission_claim = "roles"
implicit_actions = []
[server.auth.oidc]
client_id = "kit"
"#;
const GRANTS_BY_REPOSITORY: &str = r#"
[server.auth]
jwt_issuer = "http://127.0.0.1:41400"
jwt_audience = ["lore"]
resource_claim = "resources"
[server.auth.oidc]
client_id = "kit"
resource_template = "https://lore.example.com/partitions/{id}"
"#;

fn kit(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(KIT).unwrap()).join(name)
}

fn token(name: &str) -> String {
    std::fs::read_to_string(kit(&format!("{name}.jwt"))).unwrap()
}

#[derive(Default)]
struct Setup<'a> {
    certificate: Option<&'a str>,
    sign_in: &'a str,
    store: Option<PathBuf>,
}

struct Server {
    folder: TempDir,
    scheme: &'static str,
    port: u16,
    health: u16,
    process: Child,
    started: Instant,
}

impl Server {
    fn start(setup: Setup<'_>) -> Self {
        let folder = TempDir::new().unwrap();
        let [port, health] = [Listener::start(), Listener::start()]
            .map(|free| free.stream.local_addr().unwrap().port());
        let store = match setup.store {
            Some(store) => store,
            None => folder.path().join("store"),
        };
        std::fs::create_dir_all(&store).unwrap();
        let mut settings = format!(
            "[server.quic]\nport = {port}\nnum_sockets = 1\n[server.grpc]\nport = {port}\n\
             [server.http]\nport = {health}\n{}",
            setup.sign_in
        );
        for kind in ["immutable", "mutable"] {
            settings +=
                &format!("[{kind}_store.local]\npath = {store:?}\nflush_delay_seconds = 1\n");
        }
        for (name, kind) in
            setup.certificate.iter().flat_map(|name| [(name, "quic"), (name, "grpc")])
        {
            let [public, private] = ["pem", "key"].map(|end| kit(&format!("{name}.{end}")));
            settings += &format!(
                "[server.{kind}.certificate]\ncert_file = {public:?}\npkey_file = {private:?}\n"
            );
        }
        std::fs::write(folder.path().join("local.toml"), settings).unwrap();
        let process = Self::launch(folder.path(), health);
        let scheme = if setup.certificate.is_some() { "lores" } else { "lore" };
        Self { folder, scheme, port, health, process, started: Instant::now() }
    }

    fn launch(folder: &Path, health: u16) -> Child {
        let libraries = kit("image/usr/lib/x86_64-linux-gnu");
        let log =
            std::fs::File::options().create(true).append(true).open(folder.join("log")).unwrap();
        let mut process = Command::new(libraries.join("ld-linux-x86-64.so.2"))
            .arg("--library-path")
            .arg(&libraries)
            .arg(kit("image/usr/local/bin/loreserver"))
            .arg("--config")
            .arg(folder)
            .env("RUST_LOG", "info")
            .env("TMPDIR", folder)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let started = Instant::now();
        while !is_healthy(health) {
            let ended = process.try_wait().unwrap();
            if ended.is_some() || started.elapsed() > START_LIMIT {
                let said = std::fs::read_to_string(folder.join("log")).unwrap();
                process.kill().unwrap();
                panic!("the server did not start ({ended:?}): {said}");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        process
    }

    fn plain() -> Self {
        Self::start(Setup::default())
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn url(&self) -> String {
        format!("{}://{}", self.scheme, self.host())
    }

    fn known(&self, token: Option<&str>) -> Option<LoreServer> {
        Some(LoreServer {
            url: self.url(),
            confirmed: vec![self.host(), ISSUER.to_owned()],
            token: token.map(|token| LoreToken::parse(token).unwrap()),
        })
    }

    fn repository(&self, token: &str) -> Workspace {
        self.named_repository(REPOSITORY, token)
    }

    fn named_repository(&self, name: &str, token: &str) -> Workspace {
        let workspace = empty();
        workspace.library_at(CREATE_ON_SERVER, &format!("{}/{name}", self.url()), token);
        workspace
    }

    fn cloned(&self, token: Option<&str>) -> Workspace {
        let workspace = empty();
        workspace.clone_from(self, token, &|| false, (DEADLINE, GRACE)).unwrap();
        workspace
    }

    fn signal(&self, name: &str) {
        let command = format!("kill -{name} {}", self.process.id());
        assert!(Command::new("sh").args(["-c", &command]).status().unwrap().success());
    }

    fn stop(&mut self, signal: &str) {
        self.signal(signal);
        self.process.wait().unwrap();
    }

    fn start_again(&mut self) {
        self.process = Self::launch(self.folder.path(), self.health);
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.folder.path().join("log")).unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.process.try_wait().unwrap().is_none() {
            self.process.kill().unwrap();
            self.process.wait().unwrap();
        }
        let test = std::thread::current();
        println!("{} ms in all: {:?}", self.started.elapsed().as_millis(), test.name());
        if std::thread::panicking() {
            let log = self.log();
            let lines: Vec<_> = log.lines().collect();
            println!("server log:\n{}", lines[lines.len().saturating_sub(25)..].join("\n"));
        }
    }
}

fn is_healthy(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else { return false };
    let mut answer = String::new();
    stream
        .write_all(b"GET /health_check HTTP/1.1\r\nHost: kit\r\nConnection: close\r\n\r\n")
        .and_then(|()| stream.read_to_string(&mut answer))
        .is_ok_and(|_| answer.starts_with("HTTP/1.1 200"))
}

fn empty() -> Workspace {
    Workspace { folder: TempDir::new().unwrap(), private: TempDir::new().unwrap() }
}

impl Workspace {
    fn clone_from(
        &self,
        server: &Server,
        token: Option<&str>,
        stop: &dyn Fn() -> bool,
        patience: (Duration, Duration),
    ) -> Result<LoreOutcome> {
        let waiting = TempDir::new().unwrap();
        let waiting = waiting.path().canonicalize().unwrap();
        let call = LoreCall::Clone { repository: REPOSITORY.to_owned(), waiting };
        self.watched(call, server.known(token), stop, patience)
    }

    fn history(&self) -> Vec<LoreRevision> {
        history(self.root(), None, 100, &|| Ok(())).unwrap().revisions
    }

    fn head(&self) -> Option<String> {
        history(self.root(), None, 1, &|| Ok(())).unwrap().head
    }

    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        self.bytes()
            .into_iter()
            .map(|(path, bytes)| (path.strip_prefix(self.root()).unwrap().to_owned(), bytes))
            .filter(|(path, _)| !path.starts_with(".lore"))
            .collect()
    }

    fn exchanged(&self, call: LoreCall, server: &Server) -> LoreExchange {
        exchange(self.reach(call, server.known(None)))
    }

    fn pushed(&self, server: &Server, path: &str, content: &[u8]) -> String {
        self.write(path, content);
        let (revision, _) = self.committed(&[path], path);
        assert_eq!(self.exchanged(LoreCall::Push, server).revision, revision);
        revision
    }
}

fn exchange(outcome: Result<LoreOutcome>) -> LoreExchange {
    match outcome.unwrap() {
        LoreOutcome::Exchanged(exchange) => exchange,
        other => panic!("expected an exchange, got {other:?}"),
    }
}

fn noise(seed: u64, length: usize) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    std::iter::repeat_with(|| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as u8
    })
    .take(length)
    .collect()
}

fn after(delay: Duration) -> impl Fn() -> bool {
    let started = Instant::now();
    move || started.elapsed() >= delay
}

fn killed(outcome: &Result<LoreOutcome>) -> bool {
    match outcome {
        Ok(_) => false,
        Err(Error::Lore {
            refusal: LoreRefusal::Stopped | LoreRefusal::OutcomeUnknown, ..
        }) => true,
        Err(other) => panic!("expected an end or a kill, got {other:?}"),
    }
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_push_arrives_whole_in_a_clone() {
    let server = Server::plain();
    let first = server.repository("");
    first.write("folder/large.bin", &noise(1, 4 * MEGABYTE));
    first.write("folder/empty", b"");
    first.committed(&["folder"], "two files");
    first.pushed(&server, "note.txt", b"one\n");
    first.pushed(&server, "note.txt", b"two\n");

    let second = server.cloned(None);

    assert_eq!(first.files().len(), 3);
    assert_eq!(second.files(), first.files());
    assert_eq!(second.history(), first.history());
    assert!(second.history().iter().all(|revision| revision.damage.is_none()));
    assert!(second.changes().is_empty());
}

#[test]
#[ignore = "needs the Lore server image"]
fn an_older_revision_of_a_clone_loads_only_what_is_opened() {
    let mut server = Server::plain();
    let first = server.repository("");
    let names = ["note.bin", "other.bin", "still.bin"];
    for (index, name) in names.iter().enumerate() {
        first.write(name, &noise(1 + index as u64, MEGABYTE));
    }
    first.committed(&names, "one");
    first.write("note.bin", &noise(11, MEGABYTE));
    first.write("other.bin", &noise(12, MEGABYTE));
    first.committed(&names[..2], "two");
    let older = first.head().unwrap();
    for name in names {
        first.write(name, b"new\n");
    }
    first.committed(&names, "three");
    first.exchanged(LoreCall::Push, &server);
    let second = server.cloned(None);
    let before = (second.files(), second.changes(), second.head());
    let opened = |name: &str| file_contents(second.root(), &older, name, &|| Ok(()));
    let whole = |name: &str| file_at(second.root(), &older, name, &|| Ok(()));
    let changes = |paths| LoreCall::LoadChanges { revision: older.clone(), paths };
    let load = |server: &Server, call| second.reach(call, server.known(None));
    let absent = LoreRefusal::NotOnThisComputer;
    assert_eq!(refusal(opened("note.bin")), absent);

    std::thread::sleep(FLUSHED);
    server.stop("KILL");
    assert_eq!(refusal(load(&server, changes(None))), LoreRefusal::ServerUnreachable);
    assert_eq!(refusal(opened("note.bin")), absent);
    server.start_again();

    assert_eq!(load(&server, changes(Some(Vec::new()))).unwrap(), LoreOutcome::Loaded);
    assert_eq!(changed_files(second.root(), &older, &|| Ok(())).unwrap().files.len(), 2);
    assert_eq!(refusal(opened("note.bin")), absent);

    load(&server, changes(Some(vec!["note.bin".to_owned()]))).unwrap();
    assert_eq!(opened("note.bin").unwrap(), file_contents_of(&first, &older, "note.bin"));
    assert_eq!(refusal(opened("other.bin")), absent);

    load(&server, changes(None)).unwrap();
    assert_eq!(opened("other.bin").unwrap(), file_contents_of(&first, &older, "other.bin"));
    assert_eq!(refusal(whole("still.bin")), absent);

    let file = LoreCall::LoadFile { revision: older.clone(), path: "still.bin".to_owned() };
    load(&server, file).unwrap();
    assert_eq!(whole("still.bin").unwrap(), noise(3, MEGABYTE));
    assert_eq!((second.files(), second.changes(), second.head()), before);
}

fn file_contents_of(workspace: &Workspace, revision: &str, path: &str) -> LoreFileContents {
    file_contents(workspace.root(), revision, path, &|| Ok(())).unwrap()
}

#[test]
#[ignore = "needs the Lore server image"]
fn history_past_the_first_revisions_is_loaded_when_it_is_asked_for() {
    let server = Server::plain();
    let first = server.repository("");
    first.library(COMMIT_OFTEN);
    first.exchanged(LoreCall::Push, &server);
    let second = server.cloned(None);
    let read = |from: &Workspace, awaited| {
        history(from.root(), awaited, MAX_HISTORY_REVISIONS, &|| Ok(())).unwrap()
    };
    let newest = read(&second, None);
    assert_eq!(newest, read(&first, None));
    assert_eq!(newest.revisions.len(), MAX_HISTORY_REVISIONS);
    let next = newest.awaited;
    let known = read(&second, Some(&next)).revisions.into_iter().map(|revision| revision.id);
    let revisions = absent_revisions(second.root(), known, &|| Ok(())).unwrap();
    assert_eq!(revisions.len(), 1);

    let load = LoreCall::LoadHistory { revisions };
    assert_eq!(second.reach(load, server.known(None)).unwrap(), LoreOutcome::Loaded);

    let older = read(&second, Some(&next));
    assert_eq!(older, read(&first, Some(&next)));
    assert_eq!(older.revisions.len(), OLDER_REVISIONS);
    assert!(older.revisions.iter().all(|revision| revision.damage.is_none()));
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_clone_shows_both_lines_of_a_merge() {
    let server = Server::plain();
    let first = server.repository("");
    let parents = first.merged();
    let merge = first.head().unwrap();
    assert_eq!(first.exchanged(LoreCall::Push, &server).revision, merge);

    let second = server.cloned(None);

    let history = second.history();
    assert_eq!(history[0].parents, parents);
    assert_eq!(history.len(), 5);
    assert!(history.iter().all(|revision| revision.damage.is_none()));
    assert_eq!(history, first.history());
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_fetch_changes_no_file_no_mark_and_no_revision() {
    let server = Server::plain();
    let first = server.repository("");
    first.pushed(&server, "note.txt", b"one\n");
    let second = server.cloned(None);
    second.write("staged.txt", b"staged\n");
    second.stage(&["staged.txt"]).unwrap();
    second.write("note.txt", b"mine\n");
    let arriving = first.pushed(&server, "note.txt", b"two\n");
    let before = (second.files(), second.changes(), second.head());

    let fetched = second.exchanged(LoreCall::Fetch, &server);

    assert_eq!(fetched.revision, arriving);
    assert_eq!((second.files(), second.changes(), second.head()), before);
    assert_eq!(revision(second.root(), &arriving, &|| Ok(())).unwrap().id, arriving);
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_pull_keeps_local_changes_and_refuses_the_ones_in_its_way() {
    let server = Server::plain();
    let first = server.repository("");
    first.pushed(&server, "note.txt", b"one\n");
    first.pushed(&server, "other.txt", b"one\n");
    let second = server.cloned(None);
    second.write("other.txt", b"mine\n");
    let arriving = first.pushed(&server, "note.txt", b"two\n");
    assert_eq!(second.exchanged(LoreCall::Pull, &server).revision, arriving);
    assert_eq!(second.head(), Some(arriving.clone()));
    assert_eq!(second.content("note.txt").unwrap(), b"two\n");
    assert_eq!(second.content("other.txt").unwrap(), b"mine\n");

    let newer = first.pushed(&server, "other.txt", b"two\n");
    let before = second.files();
    let refused = second.reach(LoreCall::Pull, server.known(None));
    assert_eq!(refusal(refused), LoreRefusal::LocalChangeInTheWay);
    assert_eq!((second.files(), second.head()), (before, Some(arriving)));

    second.discard(&["other.txt"]).unwrap();
    assert_eq!(second.exchanged(LoreCall::Pull, &server).revision, newer);
    assert_eq!(second.files(), first.files());
}

#[test]
#[ignore = "needs the Lore server image"]
fn two_new_histories_are_never_joined_on_their_own() {
    let server = Server::plain();
    let first = server.repository("");
    first.pushed(&server, "note.txt", b"one\n");
    let second = server.cloned(None);
    first.pushed(&server, "first.txt", b"first\n");
    second.write("second.txt", b"second\n");
    second.committed(&["second.txt"], "second");
    let before = (second.files(), second.history(), second.changes());

    for call in [LoreCall::Push, LoreCall::Pull] {
        assert_eq!(refusal(second.reach(call, server.known(None))), LoreRefusal::Diverged);
        assert_eq!((second.files(), second.history(), second.changes()), before);
    }
    assert_eq!(server.cloned(None).history(), first.history());
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_push_killed_anywhere_is_finished_by_the_next_one() {
    let server = Server::plain();
    let first = server.repository("");
    first.pushed(&server, "0.bin", &noise(1, 2 * MEGABYTE));
    let started = Instant::now();
    first.write("1.bin", &noise(2, 2 * MEGABYTE));
    first.committed(&["1.bin"], "1");
    let pushing = Instant::now();
    first.exchanged(LoreCall::Push, &server);
    let span = pushing.elapsed();
    println!("push span {} ms, {} ms in all", span.as_millis(), started.elapsed().as_millis());
    let mut kills = 0;
    for step in 1..=KILLS {
        let name = format!("step-{step}.bin");
        first.write(&name, &noise(10 + u64::from(step), 2 * MEGABYTE));
        let (revision, _) = first.committed(&[&name], &name);
        let before = (first.files(), first.history());
        let stop = after(span * step / KILLS);
        let outcome = first.watched(LoreCall::Push, server.known(None), &stop, AT_ONCE);
        kills += u32::from(killed(&outcome));
        assert!(first.changes().is_empty(), "step {step}");
        assert_eq!((first.files(), first.history()), before, "step {step}");
        let repeated = first.exchanged(LoreCall::Push, &server);
        assert_eq!(repeated.revision, revision, "step {step}");
    }
    println!("{kills} of {KILLS} pushes were killed");
    assert!(kills >= KILLS / 2);
    let second = server.cloned(None);
    assert_eq!((second.files(), second.history()), (first.files(), first.history()));
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_pull_killed_anywhere_keeps_local_work_and_is_finished_by_the_next_one() {
    let server = Server::plain();
    let first = server.repository("");
    first.pushed(&server, "mine.txt", b"one\n");
    first.pushed(&server, "shared.bin", &noise(1, 2 * MEGABYTE));
    let second = server.cloned(None);
    second.write("mine.txt", b"mine\n");
    first.pushed(&server, "shared.bin", &noise(2, 2 * MEGABYTE));
    let pulling = Instant::now();
    second.exchanged(LoreCall::Pull, &server);
    let span = pulling.elapsed();
    println!("pull span {} ms", span.as_millis());
    let mut kills = 0;
    let mut stuck = Vec::new();
    for step in 1..=KILLS {
        let old = (second.head(), second.content("shared.bin"));
        let name = format!("step-{step}.bin");
        first.write(&name, &noise(50 + u64::from(step), MEGABYTE));
        first.write("shared.bin", &noise(100 + u64::from(step), 2 * MEGABYTE));
        let (revision, _) = first.committed(&[&name, "shared.bin"], &name);
        first.exchanged(LoreCall::Push, &server);
        let new = (Some(revision), first.content("shared.bin"));
        let stop = after(span * step / KILLS);
        let outcome = second.watched(LoreCall::Pull, server.known(None), &stop, AT_ONCE);
        kills += u32::from(killed(&outcome));
        let changes = second.changes();
        let left = (second.head(), second.content("shared.bin"));
        println!(
            "step {step}: new revision {}, new content {}, changes {changes:?}",
            left.0 == new.0,
            left.1 == new.1
        );
        assert!(left.0 == old.0 || left.0 == new.0, "step {step}: another revision");
        assert!(left.1 == old.1 || left.1 == new.1, "step {step}: half a file");
        assert_eq!(second.content("mine.txt").unwrap(), b"mine\n", "step {step}");
        if let Err(error) = second.reach(LoreCall::Pull, server.known(None)) {
            stuck.push(format!("step {step}: {error}"));
            let paths = ["shared.bin", name.as_str()];
            println!("discard: {:?}", second.discard(&paths));
            second.exchanged(LoreCall::Pull, &server);
        }
        assert_eq!(second.head(), new.0, "step {step}");
        assert_eq!(second.content("shared.bin"), new.1, "step {step}");
        assert_eq!(second.content(&name), first.content(&name), "step {step}");
        assert_eq!(second.content("mine.txt").unwrap(), b"mine\n", "step {step}");
    }
    println!("{kills} of {KILLS} pulls were killed");
    assert!(kills >= KILLS / 2);
    assert!(stuck.is_empty(), "{stuck:#?}");
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_killed_clone_leaves_nothing_under_the_chosen_name() {
    let server = Server::plain();
    let first = server.repository("");
    first.pushed(&server, "large.bin", &noise(1, 4 * MEGABYTE));
    let cloning = Instant::now();
    server.cloned(None);
    let span = cloning.elapsed();
    println!("clone span {} ms", span.as_millis());
    let mut kills = 0;
    for step in 1..=KILLS {
        let second = empty();
        let stop = after(span * step / KILLS);
        let outcome = second.clone_from(&server, None, &stop, AT_ONCE);
        if killed(&outcome) {
            kills += 1;
            if second.bytes().is_empty() {
                second.clone_from(&server, None, &|| false, (DEADLINE, GRACE)).unwrap();
            }
        }
        assert_eq!((second.files(), second.history()), (first.files(), first.history()));
    }
    println!("{kills} of {KILLS} clones were killed");
    assert!(kills >= KILLS / 2);
}

fn assert_refused_in_time(workspace: &Workspace, call: &LoreCall, server: &Server) {
    let before = (workspace.files(), workspace.history());
    let started = Instant::now();
    let outcome = workspace.watched(call.clone(), server.known(None), &|| false, PATIENCE);
    println!("{} ms {call:?}: {outcome:?}", started.elapsed().as_millis());
    let refusal = refusal(outcome);
    assert!(
        matches!(refusal, LoreRefusal::ServerUnreachable | LoreRefusal::Stopped),
        "{call:?}: {refusal:?}"
    );
    assert!(started.elapsed() < ANSWER_LIMIT, "{call:?}");
    assert_eq!((workspace.files(), workspace.history()), before, "{call:?}");
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_silent_or_stopped_server_is_refused_in_time_and_changes_nothing() {
    let mut server = Server::plain();
    let first = server.repository("");
    first.pushed(&server, "note.txt", b"one\n");
    first.write("large.bin", &noise(1, 4 * MEGABYTE));
    let (revision, _) = first.committed(&["large.bin"], "large");
    std::thread::sleep(FLUSHED);

    server.signal("STOP");
    for call in &EXCHANGES {
        assert_refused_in_time(&first, call, &server);
    }
    let clone = empty();
    let started = Instant::now();
    let refused = refusal(clone.clone_from(&server, None, &|| false, PATIENCE));
    assert!(matches!(refused, LoreRefusal::ServerUnreachable | LoreRefusal::Stopped));
    assert!(started.elapsed() < ANSWER_LIMIT);
    assert!(clone.bytes().is_empty());
    server.signal("CONT");
    server.stop("TERM");
    for call in &EXCHANGES {
        assert_refused_in_time(&first, call, &server);
    }
    assert!(first.changes().is_empty());

    server.start_again();
    assert_eq!(first.exchanged(LoreCall::Push, &server).revision, revision);
    assert_eq!(server.cloned(None).files(), first.files());
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_connection_cut_during_a_push_is_refused_and_the_next_push_finishes() {
    let mut server = Server::plain();
    let first = server.repository("");
    first.pushed(&server, "0.bin", &noise(1, 8 * MEGABYTE));
    for (step, signal) in [(1, "STOP"), (2, "KILL")] {
        std::thread::sleep(FLUSHED);
        let name = format!("{step}.bin");
        first.write(&name, &noise(1 + step, 32 * MEGABYTE));
        let (revision, _) = first.committed(&[&name], &name);
        let before = (first.files(), first.history());
        let cut = Cell::new(false);
        let stored = || {
            files_in(&server.folder.path().join("store")).iter().map(|path| size(path)).sum::<u64>()
        };
        let arrived = stored() + 8 * MEGABYTE as u64;
        let watch = || {
            if !cut.get() && stored() > arrived {
                server.signal(signal);
                cut.set(true);
            }
            false
        };
        let started = Instant::now();
        let outcome = first.watched(LoreCall::Push, server.known(None), &watch, PATIENCE);
        println!("{signal} after {} ms: {outcome:?}", started.elapsed().as_millis());
        assert!(cut.get());
        assert!(started.elapsed() < ANSWER_LIMIT);
        refusal(outcome);
        assert_eq!((first.files(), first.history()), before);
        if signal == "STOP" {
            server.signal("CONT");
        } else {
            server.process.wait().unwrap();
            server.start_again();
        }
        assert_eq!(first.exchanged(LoreCall::Push, &server).revision, revision);
    }
    assert_eq!(server.cloned(None).files(), first.files());
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_full_server_is_refused_and_changes_nothing() {
    let server = Server::start(Setup { store: Some(kit("full/store")), ..Setup::default() });
    let first = server.repository("");
    first.pushed(&server, "note.txt", b"one\n");
    first.write("large.bin", &noise(1, 48 * MEGABYTE));
    first.committed(&["large.bin"], "large");
    let before = (first.files(), first.history());
    let started = Instant::now();
    let outcome = first.reach(LoreCall::Push, server.known(None));
    println!("full after {} ms: {outcome:?}", started.elapsed().as_millis());
    refusal(outcome);
    assert_eq!((first.files(), first.history()), before);
    assert!(first.changes().is_empty());
}

#[test]
#[ignore = "needs the Lore server image"]
fn only_a_trusted_certificate_for_this_name_is_accepted() {
    let writer = token("writer");
    let protected = |name| Server::start(Setup { certificate: Some(name), ..Setup::default() });
    let trusted = protected("trusted");
    let first = trusted.repository("");
    first.write("note.txt", b"one\n");
    let (revision, _) = first.committed(&["note.txt"], "one");
    let pushed = first.reach(LoreCall::Push, trusted.known(Some(&writer)));
    assert_eq!(exchange(pushed).revision, revision);
    assert_eq!(trusted.cloned(Some(&writer)).files(), first.files());

    for name in ["misnamed", "unknown"] {
        let server = protected(name);
        let other = first.reach(LoreCall::Push, server.known(Some(&writer)));
        assert_eq!(refusal(other), LoreRefusal::HostNotConfirmed, "{name}");
        name_server(&first, &server.url());
        for call in EXCHANGES {
            let outcome = first.reach(call, server.known(Some(&writer)));
            println!("{name}: {outcome:?}");
            assert_eq!(refusal(outcome), LoreRefusal::ServerUnreachable, "{name}");
        }
        assert!(!server.log().contains(&writer));
        name_server(&first, &trusted.url());
    }
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_protected_address_is_never_asked_in_clear_text() {
    let listener = Listener::start();
    let workspace = Workspace::create();
    let url = format!("lores://{}", listener.host());
    name_server(&workspace, &url);
    let writer = token("writer");
    let server = known(&url, &listener.host())
        .map(|server| LoreServer { token: LoreToken::parse(&writer).ok(), ..server });
    refusal(workspace.watched(LoreCall::Fetch, server, &|| false, PATIENCE));
    let mut heard = vec![0; MEGABYTE];
    let mut asked = 0;
    while let Ok(packet) = listener.packets.recv(&mut heard) {
        asked += 1;
        assert!(!holds(&heard[..packet], &writer));
    }
    while let Ok((mut stream, _)) = listener.stream.accept() {
        asked += 1;
        heard.clear();
        stream.set_nonblocking(true).unwrap();
        drop(stream.read_to_end(&mut heard));
        assert_eq!(heard.first(), Some(&TLS_HANDSHAKE));
        assert!(!holds(&heard, &writer));
    }
    assert!(asked > 0);
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|part| part == text.as_bytes())
}

fn size(path: &Path) -> u64 {
    path.metadata().map_or(0, |found| found.len())
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.is_file() {
                found.push(path);
            }
        }
    }
    found
}

fn holding(folder: &Path, text: &str) -> Vec<PathBuf> {
    let holds = |path: &PathBuf| holds(&std::fs::read(path).unwrap(), text);
    files_in(folder).into_iter().filter(holds).collect()
}

fn helpers_holding(text: &str) -> (u32, u32) {
    let mut seen = (0, 0);
    for entry in std::fs::read_dir("/proc").unwrap() {
        let process = entry.unwrap().path();
        let read = |name| std::fs::read(process.join(name)).ok();
        let Some((arguments, variables)) = read("cmdline").zip(read("environ")) else { continue };
        if holds(&arguments, HELPER) {
            seen.0 += 1;
            seen.1 += u32::from(holds(&arguments, text) || holds(&variables, text));
        }
    }
    seen
}

fn kept_secret(
    workspace: &Workspace,
    server: &Server,
    call: LoreCall,
    token: &str,
) -> Result<LoreOutcome> {
    let seen = Cell::new((0, 0));
    let watch = || {
        let (helpers, holding) = helpers_holding(token);
        seen.set((seen.get().0 + helpers, seen.get().1 + holding));
        false
    };
    let outcome = workspace.watched(call, server.known(Some(token)), &watch, (DEADLINE, GRACE));
    assert!(!format!("{outcome:?}").contains(token));
    assert!(seen.get().0 > 0 && seen.get().1 == 0, "{:?}", seen.get());
    for folder in [workspace.root(), workspace.private.path()] {
        assert_eq!(holding(folder, token), Vec::<PathBuf>::new());
        let planted = folder.join("planted");
        std::fs::write(&planted, format!("before {token} after")).unwrap();
        assert_eq!(holding(folder, token), std::slice::from_ref(&planted));
        std::fs::remove_file(planted).unwrap();
    }
    let sign_in = workspace.private.path().join("auth");
    let kept = if sign_in.exists() { files_in(&sign_in) } else { Vec::new() };
    assert!(kept.iter().all(|path| size(path) == 0), "{kept:?}");
    outcome
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_missing_expired_or_weak_token_is_named_and_no_token_is_kept() {
    let server = Server::start(Setup { sign_in: ONE_GRANT_FOR_ALL, ..Setup::default() });
    let [writer, reader, expired] = ["writer", "reader", "expired"].map(token);
    let first = server.repository(&writer);
    first.write("note.txt", b"one\n");
    let (revision, _) = first.committed(&["note.txt"], "one");
    let mut wrong = Vec::new();
    for (token, call, expected) in [
        (None, LoreCall::Push, LoreRefusal::NotSignedIn),
        (None, LoreCall::Fetch, LoreRefusal::NotSignedIn),
        (None, LoreCall::Pull, LoreRefusal::NotSignedIn),
        (Some(&expired), LoreCall::Push, LoreRefusal::NotSignedIn),
        (Some(&expired), LoreCall::Fetch, LoreRefusal::NotSignedIn),
        (Some(&reader), LoreCall::Push, LoreRefusal::NotAllowed),
    ] {
        let case = format!("{} {call:?}", token.map_or("no token", |_| "token"));
        let outcome = first.reach(call, server.known(token.map(String::as_str)));
        println!("{case}: {outcome:?}");
        if !matches!(&outcome, Err(Error::Lore { refusal, .. }) if *refusal == expected) {
            wrong.push(format!("{case}, expected {expected:?}: {outcome:?}"));
        }
    }
    let unasked =
        LoreServer { confirmed: vec![server.host()], ..server.known(Some(&writer)).unwrap() };
    let refused = first.reach(LoreCall::Push, Some(unasked));
    assert_eq!(refusal(refused), LoreRefusal::HostNotConfirmed);
    let refused = kept_secret(&first, &server, LoreCall::Push, &reader);
    assert_eq!(refusal(refused), LoreRefusal::NotAllowed);
    assert_eq!(exchange(kept_secret(&first, &server, LoreCall::Push, &writer)).revision, revision);
    assert_eq!(first.head(), Some(revision));
    let second = server.cloned(Some(&reader));
    assert_eq!(second.files(), first.files());
    let without = empty();
    let outcome = without.clone_from(&server, None, &|| false, (DEADLINE, GRACE));
    println!("clone without a token: {outcome:?}");
    assert_eq!(refusal(outcome), LoreRefusal::NotSignedIn);
    assert!(without.bytes().is_empty());
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_token_exchanged_for_one_repository_is_not_kept() {
    let server = Server::start(Setup { sign_in: GRANTS_BY_REPOSITORY, ..Setup::default() });
    let writer = token("writer");
    let first = server.repository(&writer);
    first.write("note.txt", b"one\n");
    let (revision, _) = first.committed(&["note.txt"], "one");
    assert_eq!(exchange(kept_secret(&first, &server, LoreCall::Push, &writer)).revision, revision);
    let asked = std::fs::read_to_string(kit("issuer.log")).unwrap();
    assert!(asked.contains("POST /token"));
    for folder in [first.root(), first.private.path()] {
        assert_eq!(holding(folder, &token("exchanged")), Vec::<PathBuf>::new());
    }
    let second = server.cloned(Some(&writer));
    assert_eq!(second.head().as_ref(), Some(&revision));
    assert_eq!(
        exchange(kept_secret(&second, &server, LoreCall::Fetch, &writer)).revision,
        revision
    );
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_pull_never_writes_through_a_link_out_of_the_repository() {
    let server = Server::plain();
    let first = server.repository("");
    first.pushed(&server, "folder/file", b"one\n");
    first.pushed(&server, "single", b"one\n");
    let second = server.cloned(None);
    let outside = Outside::create();
    outside.replace(&second);
    first.pushed(&server, "folder/file", b"two\n");
    first.pushed(&server, "folder/new", b"new\n");
    first.pushed(&server, "single", b"two\n");
    let before = second.head();

    let outcome = second.reach(LoreCall::Pull, server.known(None));

    println!("pull through links: {outcome:?}");
    let refusal = refusal(outcome);
    assert!(
        matches!(refusal, LoreRefusal::LinkInPath | LoreRefusal::LocalChangeInTheWay),
        "{refusal:?}"
    );
    outside.assert_untouched();
    assert_eq!(second.head(), before);
    assert!(second.root().join("folder").is_symlink() && second.root().join("single").is_symlink());
}

#[test]
#[ignore = "needs the Lore server image"]
fn a_pull_that_brings_a_linked_repository_writes_nothing() {
    let server = Server::plain();
    let inner = server.named_repository("inner", "");
    inner.pushed(&server, "inside.txt", b"inside\n");
    let first = server.repository("");
    first.pushed(&server, "note.txt", b"one\n");
    let second = server.cloned(None);
    first.library_at(ADD_LINK, &format!("{}/inner", server.url()), "");
    first.commit("link").unwrap();
    first.exchanged(LoreCall::Push, &server);
    let before = (second.files(), second.history());

    let outcome = second.reach(LoreCall::Pull, server.known(None));

    println!("pull of a link: {outcome:?}");
    assert_eq!(refusal(outcome), LoreRefusal::LinkedRepositoryArrives);
    assert_eq!((second.files(), second.history()), before);
}
