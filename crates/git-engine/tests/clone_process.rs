#![cfg(unix)]

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use git_engine::{
    CloneProcess, CredentialRequest, CredentialSource, GitCredential, RepositoryCredentials,
    SshTransport,
};
use shared_errors::{Error, RemoteCloneRefusal};
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneFailure,
    CloneProgressUpdate, CloneStage, CloneTransport, CloneUrl,
};

const DESTINATION_NAME: &str = "dest";
const STAGING_PREFIX: &str = ".gitvane-clone-";
const SYMLINK_NAME: &str = "outside-link";
const OUTSIDE_MARKER: &str = "outside-marker";
const LOCAL_SOURCE_NAME: &str = "local-source";
const LOCAL_TRACKED_FILE: &str = "tracked.txt";
const LOCAL_TRACKED_CONTENT: &str = "fixture\n";
const ATTRIBUTES_FILE: &str = ".gitattributes";
const SHALLOW_SOURCE_COMMITS: u32 = 3;
const ORIGIN_REMOTE: &str = "origin";
const SECRET: &str = "s3cr3ttoken";
const REDACTED: &str = "<redacted>";
const SSH_URL: &str = "ssh://git@example.test/repository.git";
const REFUSING_SSH: &str = "#!/bin/sh\nprintf \"fatal: unable to access 'https://fixture:s3cr3ttoken@example.test/repo.git/'\\n\" >&2\nexit 128\n";
const CANCEL_DEADLINE: Duration = Duration::from_secs(10);

struct NoStoredCredentials;

impl RepositoryCredentials for NoStoredCredentials {
    fn for_repository(&self, _: &Path, _: Arc<AtomicBool>) -> Arc<dyn CredentialSource> {
        Arc::new(Self)
    }
}

impl CredentialSource for NoStoredCredentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential, Error> {
        Err(Error::MissingCredential { host: request.remote().host().to_owned(), username: None })
    }

    fn ssh_transport(&self, _: &CredentialRequest) -> Result<SshTransport, Error> {
        Ok(SshTransport::UserConfig)
    }
}

struct Fixture {
    root: tempfile::TempDir,
    source: PathBuf,
    head: git2::Oid,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let programs = root.path().join("programs");
        std::fs::create_dir(&programs).unwrap();
        unsafe { std::env::set_var("PATH", &programs) };
        let (source, head) = local_source(root.path(), "");
        Self { root, source, head }
    }

    fn destination_path(&self) -> PathBuf {
        self.root.path().join(DESTINATION_NAME)
    }

    fn staging_directories(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.root.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.file_name().unwrap().to_str().unwrap().starts_with(STAGING_PREFIX))
            .collect()
    }

    fn process(&self) -> CloneProcess {
        clone_process(self.source.to_str().unwrap(), &self.destination_path(), CloneDepthMode::Full)
    }
}

fn local_source(root: &Path, attributes: &str) -> (PathBuf, git2::Oid) {
    let source = root.join(LOCAL_SOURCE_NAME);
    let repository = git2::Repository::init(&source).unwrap();
    std::fs::write(source.join(LOCAL_TRACKED_FILE), LOCAL_TRACKED_CONTENT).unwrap();
    std::fs::write(source.join(ATTRIBUTES_FILE), attributes).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(LOCAL_TRACKED_FILE)).unwrap();
    index.add_path(Path::new(ATTRIBUTES_FILE)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let head =
        repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    (source, head)
}

fn clone_process(url: &str, destination: &Path, depth_mode: CloneDepthMode) -> CloneProcess {
    CloneProcess::new(
        CloneUrl::try_from(url.to_owned()).unwrap(),
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        depth_mode,
        Arc::new(NoStoredCredentials),
    )
}

fn assert_cloned(completion: CloneCompletion, destination: &Path, head: git2::Oid) {
    assert_eq!(
        completion,
        CloneCompletion::Succeeded {
            head_oid: Some(head.to_string()),
            destination: CloneDestination::try_from(destination.to_str().unwrap().to_owned())
                .unwrap(),
            checkout_failure: None,
        }
    );
    assert_eq!(
        std::fs::read_to_string(destination.join(LOCAL_TRACKED_FILE)).unwrap(),
        LOCAL_TRACKED_CONTENT
    );
}

#[test]
fn a_clone_needs_no_git_program_and_reports_every_stage() {
    if !isolated_case("a_clone_needs_no_git_program_and_reports_every_stage") {
        return;
    }
    let fixture = Fixture::new();
    assert!(std::process::Command::new("git").arg("version").output().is_err());
    let destination = fixture.destination_path();
    let mut updates: Vec<CloneProgressUpdate> = Vec::new();
    let completion = fixture.process().run(|update| updates.push(update)).unwrap();

    completion.validate().unwrap();
    assert_cloned(completion, &destination, fixture.head);
    let cloned = git2::Repository::open(&destination).unwrap();
    assert!(cloned.statuses(None).unwrap().is_empty());
    assert!(!cloned.is_shallow());

    for update in &updates {
        update.validate().unwrap();
    }
    let observed: BTreeSet<CloneStage> = updates.iter().map(|update| update.stage).collect();
    assert_eq!(
        observed,
        BTreeSet::from([
            CloneStage::Starting,
            CloneStage::Receiving,
            CloneStage::Resolving,
            CloneStage::CheckingOut,
        ])
    );
    assert!(updates.is_sorted_by_key(|update| update.stage.rank()));
}

#[test]
fn clone_process_redacts_credentials_from_the_failure_detail() {
    if !isolated_case("clone_process_redacts_credentials_from_the_failure_detail") {
        return;
    }
    let fixture = Fixture::new();
    let program = fixture.root.path().join("refusing-ssh");
    std::fs::write(&program, REFUSING_SSH).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe { std::env::set_var("GIT_SSH_COMMAND", &program) };
    let completion = clone_process(SSH_URL, &fixture.destination_path(), CloneDepthMode::Full)
        .run(|_update| {})
        .unwrap();
    let CloneCompletion::Failed { failure, detail } = completion else {
        panic!("unexpected completion {completion:?}");
    };
    assert_eq!(failure, CloneFailure::GitFailed);
    let text = detail.unwrap();
    assert!(!text.as_str().contains(SECRET), "{}", text.as_str());
    assert!(!text.as_str().contains("fixture:"), "{}", text.as_str());
    assert!(text.as_str().contains(REDACTED), "{}", text.as_str());
    assert!(fixture.staging_directories().is_empty());
}

#[test]
fn clone_process_cancel_terminates_the_child_and_removes_the_partial_destination() {
    if !isolated_case(
        "clone_process_cancel_terminates_the_child_and_removes_the_partial_destination",
    ) {
        return;
    }
    for stage in [CloneStage::Receiving, CloneStage::CheckingOut] {
        let fixture = Fixture::new();
        let process = fixture.process();
        let cancel = process.cancel_handle();
        let mut stages: Vec<CloneStage> = Vec::new();
        let started = Instant::now();
        let completion = process
            .run(|update| {
                stages.push(update.stage);
                if update.stage == stage {
                    cancel.cancel();
                }
            })
            .unwrap();

        assert_eq!(completion, CloneCompletion::Cancelled, "{stage:?}");
        assert!(started.elapsed() < CANCEL_DEADLINE, "{stage:?}");
        assert!(stages.contains(&stage), "{stage:?}");
        assert!(fixture.destination_path().symlink_metadata().is_err(), "{stage:?}");
        assert!(fixture.staging_directories().is_empty(), "{stage:?}");
    }
}

#[test]
fn clone_process_refuses_an_existing_destination_before_staging() {
    if !isolated_case("clone_process_refuses_an_existing_destination_before_staging") {
        return;
    }
    let fixture = Fixture::new();
    let destination = fixture.destination_path();
    std::fs::create_dir(&destination).unwrap();
    let foreign = destination.join("foreign.txt");
    std::fs::write(&foreign, b"keep").unwrap();
    let mut updates = Vec::new();
    let result = fixture.process().run(|update| updates.push(update));
    assert!(matches!(
        result,
        Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })
    ));
    assert_eq!(std::fs::read(&foreign).unwrap(), b"keep");
    assert!(updates.is_empty());
    assert!(fixture.staging_directories().is_empty());
}

#[test]
fn clone_process_cancel_preserves_a_foreign_destination() {
    if !isolated_case("clone_process_cancel_preserves_a_foreign_destination") {
        return;
    }
    let fixture = Fixture::new();
    let destination = fixture.destination_path();
    let foreign = destination.join("foreign.txt");
    let process = fixture.process();
    let cancel = process.cancel_handle();
    let result = process.run(|update| {
        if update.stage == CloneStage::Receiving && !cancel.is_cancelled() {
            std::fs::create_dir(&destination).unwrap();
            std::fs::write(&foreign, b"keep").unwrap();
            cancel.cancel();
        }
    });
    assert_eq!(result.unwrap(), CloneCompletion::Cancelled);
    assert_eq!(std::fs::read(&foreign).unwrap(), b"keep");
    assert!(fixture.staging_directories().is_empty());
}

#[test]
fn clone_process_cleanup_does_not_follow_a_staging_symlink() {
    if !isolated_case("clone_process_cleanup_does_not_follow_a_staging_symlink") {
        return;
    }
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    let marker = outside.path().join(OUTSIDE_MARKER);
    std::fs::write(&marker, b"keep").unwrap();
    let process = fixture.process();
    let cancel = process.cancel_handle();
    let completion = process
        .run(|update| {
            if update.stage == CloneStage::Receiving && !cancel.is_cancelled() {
                let staging = fixture.staging_directories();
                assert_eq!(staging.len(), 1);
                std::os::unix::fs::symlink(outside.path(), staging[0].join(SYMLINK_NAME)).unwrap();
                cancel.cancel();
            }
        })
        .unwrap();
    assert_eq!(completion, CloneCompletion::Cancelled);
    assert_eq!(std::fs::read(marker).unwrap(), b"keep");
    assert!(fixture.staging_directories().is_empty());
    assert!(!fixture.destination_path().exists());
}

#[test]
fn clone_process_keeps_the_repository_when_a_required_filter_fails_the_checkout() {
    if !isolated_case(
        "clone_process_keeps_the_repository_when_a_required_filter_fails_the_checkout",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", root.path()) };
    std::fs::write(
        root.path().join(".gitconfig"),
        "[filter \"broken\"]\n\tclean = cat\n\tsmudge = false\n\trequired = true\n",
    )
    .unwrap();
    let attributes = format!("{LOCAL_TRACKED_FILE} filter=broken\n");
    let (source, head) = local_source(root.path(), &attributes);
    let parent = root.path().join("clones");
    std::fs::create_dir(&parent).unwrap();
    let destination = parent.join(DESTINATION_NAME);

    let completion = clone_process(source.to_str().unwrap(), &destination, CloneDepthMode::Full)
        .run(|_update| {})
        .unwrap();

    let CloneCompletion::Succeeded {
        head_oid,
        destination: reported,
        checkout_failure: Some(failure),
    } = completion
    else {
        panic!("unexpected completion {completion:?}");
    };
    assert_eq!(head_oid, Some(head.to_string()));
    assert_eq!(reported.as_str(), destination.to_str().unwrap());
    let detail = failure.detail.unwrap();
    assert!(detail.as_str().contains("smudge filter 'broken' failed"), "{}", detail.as_str());
    assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 1);
    let kept = git2::Repository::open(&destination).unwrap();
    assert_eq!(kept.head().unwrap().target(), Some(head));

    let retried = std::process::Command::new("git")
        .args(["-c", "filter.broken.smudge=cat", "checkout", "--force", "HEAD"])
        .current_dir(&destination)
        .output()
        .unwrap();
    assert!(retried.status.success(), "{}", String::from_utf8_lossy(&retried.stderr));
    assert_eq!(
        std::fs::read_to_string(destination.join(LOCAL_TRACKED_FILE)).unwrap(),
        LOCAL_TRACKED_CONTENT
    );
}

#[test]
fn clone_process_clones_an_absolute_local_path_source() {
    let root = tempfile::tempdir().unwrap();
    let (source, head) = local_source(root.path(), "");
    let source_text = source.to_str().unwrap();
    assert_eq!(
        CloneUrl::try_from(source_text.to_owned()).unwrap().transport(),
        CloneTransport::Local
    );
    let destination = root.path().join(DESTINATION_NAME);

    let completion =
        clone_process(source_text, &destination, CloneDepthMode::Full).run(|_update| {}).unwrap();

    assert_cloned(completion, &destination, head);
    let cloned = git2::Repository::open(&destination).unwrap();
    assert_eq!(cloned.find_remote(ORIGIN_REMOTE).unwrap().url().unwrap(), source_text);
}

#[test]
fn clone_process_shallow_depth_keeps_one_commit_from_a_file_url() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join(LOCAL_SOURCE_NAME);
    let repository = git2::Repository::init(&source).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let mut parents = Vec::new();
    for round in 0..SHALLOW_SOURCE_COMMITS {
        std::fs::write(source.join(LOCAL_TRACKED_FILE), format!("{round}\n")).unwrap();
        let mut index = repository.index().unwrap();
        index.add_path(Path::new(LOCAL_TRACKED_FILE)).unwrap();
        index.write().unwrap();
        let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
        let parent_refs: Vec<&git2::Commit> = parents.iter().collect();
        let commit = repository
            .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parent_refs)
            .unwrap();
        parents = vec![repository.find_commit(commit).unwrap()];
    }
    let url = format!("file://{}", source.display());
    let destination = root.path().join(DESTINATION_NAME);

    let completion =
        clone_process(&url, &destination, CloneDepthMode::Shallow).run(|_update| {}).unwrap();

    assert!(matches!(completion, CloneCompletion::Succeeded { .. }));
    let cloned = git2::Repository::open(&destination).unwrap();
    assert!(cloned.is_shallow());
    let mut walk = cloned.revwalk().unwrap();
    walk.push_head().unwrap();
    assert_eq!(walk.count(), 1);
    let older = parents[0].parent_id(0).unwrap();
    assert!(repository.odb().unwrap().exists(older));
    assert!(!cloned.odb().unwrap().exists(older));
}

fn write_bundle(source: &Path, file: &Path, header: &str) {
    let repository = git2::Repository::open(source).unwrap();
    let mut walk = repository.revwalk().unwrap();
    walk.push_head().unwrap();
    let mut pack = repository.packbuilder().unwrap();
    pack.insert_walk(&mut walk).unwrap();
    let mut objects = git2::Buf::new();
    pack.write_buf(&mut objects).unwrap();
    std::fs::write(file, [header.as_bytes(), &objects].concat()).unwrap();
}

#[test]
fn a_bundle_file_is_cloned_without_a_git_program() {
    if !isolated_case("a_bundle_file_is_cloned_without_a_git_program") {
        return;
    }
    let fixture = Fixture::new();
    let head = fixture.head;
    let bundle = fixture.root.path().join("work.bundle");
    write_bundle(
        &fixture.source,
        &bundle,
        &format!("# v2 git bundle\n{head} refs/heads/work\n{head} refs/tags/v1\n{head} HEAD\n\n"),
    );
    let bundle_url = bundle.to_str().unwrap();
    let destination = fixture.destination_path();
    let completion =
        clone_process(bundle_url, &destination, CloneDepthMode::Full).run(|_| {}).unwrap();

    assert_cloned(completion, &destination, head);
    let cloned = git2::Repository::open(&destination).unwrap();
    assert_eq!(cloned.head().unwrap().shorthand().unwrap(), "work");
    assert!(cloned.find_reference("refs/remotes/origin/work").is_ok());
    assert!(cloned.find_reference("refs/tags/v1").is_ok());
    assert_eq!(cloned.find_remote(ORIGIN_REMOTE).unwrap().url().unwrap(), bundle_url);
    let names: BTreeSet<_> = std::fs::read_dir(fixture.root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let expected = ["programs", LOCAL_SOURCE_NAME, "work.bundle", DESTINATION_NAME];
    assert_eq!(names, expected.map(str::to_owned).into());

    write_bundle(
        &fixture.source,
        &bundle,
        &format!("# v2 git bundle\n-{head} earlier\n{head} refs/heads/work\n\n"),
    );
    let partial = fixture.root.path().join("partial");
    let completion = clone_process(bundle_url, &partial, CloneDepthMode::Full).run(|_| {}).unwrap();
    assert!(
        matches!(
            &completion,
            CloneCompletion::Failed { detail: Some(detail), .. }
                if detail.as_str().contains("needs commits")
        ),
        "{completion:?}"
    );
    assert!(!partial.exists());
}

#[test]
fn a_local_clone_shares_the_object_files_of_its_source() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let (source, head) = local_source(root.path(), "");
    let destination = root.path().join(DESTINATION_NAME);
    let completion = clone_process(source.to_str().unwrap(), &destination, CloneDepthMode::Full)
        .run(|_| {})
        .unwrap();

    assert_cloned(completion, &destination, head);
    let name = head.to_string();
    let object = Path::new(".git/objects").join(&name[..2]).join(&name[2..]);
    let inode = |repository: &Path| std::fs::metadata(repository.join(&object)).unwrap().ino();
    assert_eq!(inode(&source), inode(&destination));
}

#[test]
fn the_post_checkout_hook_of_the_user_runs_after_a_clone() {
    if !isolated_case("the_post_checkout_hook_of_the_user_runs_after_a_clone") {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", root.path()) };
    let template = root.path().join("template");
    let hooks = template.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    std::fs::write(&hook, "#!/bin/sh\nprintf '%s %s %s' \"$1\" \"$2\" \"$3\" > hook-ran\n")
        .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let configuration = root.path().join(".gitconfig");
    std::fs::write(&configuration, "").unwrap();
    let (source, head) = local_source(root.path(), "");
    let mut ran = 0;
    for (name, setting) in [
        ("from-template", format!("[init]\n\ttemplateDir = {}\n", template.display())),
        ("from-hooks-path", format!("[core]\n\thooksPath = {}\n", hooks.display())),
    ] {
        std::fs::write(&configuration, setting).unwrap();
        let destination = root.path().join(name);
        let completion =
            clone_process(source.to_str().unwrap(), &destination, CloneDepthMode::Full)
                .run(|_| {})
                .unwrap();
        assert_cloned(completion, &destination, head);
        assert_eq!(
            std::fs::read_to_string(destination.join("hook-ran")).unwrap(),
            format!("{} {head} 1", git2::Oid::ZERO_SHA1)
        );
        ran += 1;
    }
    assert_eq!(ran, 2);
}

#[test]
fn a_clone_never_runs_a_hook_from_the_cloned_files() {
    if !isolated_case("a_clone_never_runs_a_hook_from_the_cloned_files") {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", root.path()) };
    let configuration = root.path().join(".gitconfig");
    std::fs::write(&configuration, "").unwrap();
    let (source, _) = local_source(root.path(), "");
    let ran = root.path().join("hook-ran");
    let script = format!("#!/bin/sh\ntouch {}\n", ran.display());
    let hooks = [".githooks/post-checkout", "post-checkout"];
    std::fs::create_dir(source.join(".githooks")).unwrap();
    for hook in hooks {
        std::fs::write(source.join(hook), &script).unwrap();
        std::fs::set_permissions(source.join(hook), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
    let repository = git2::Repository::open(&source).unwrap();
    let mut index = repository.index().unwrap();
    for hook in hooks {
        index.add_path(Path::new(hook)).unwrap();
    }
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let parent = repository.head().unwrap().peel_to_commit().unwrap();
    let head = repository
        .commit(Some("HEAD"), &signature, &signature, "hooks", &tree, &[&parent])
        .unwrap();
    let inside = root.path().join("inside");
    let mut cloned = 0;
    for (name, hooks_path) in [
        ("relative", ".githooks"),
        ("empty", ""),
        ("inside", inside.join(".githooks").to_str().unwrap()),
    ] {
        std::fs::write(&configuration, format!("[core]\n\thooksPath = \"{hooks_path}\"\n"))
            .unwrap();
        let destination = root.path().join(name);
        let completion =
            clone_process(source.to_str().unwrap(), &destination, CloneDepthMode::Full)
                .run(|_| {})
                .unwrap();
        assert_cloned(completion, &destination, head);
        let hook = std::fs::metadata(destination.join(hooks[0])).unwrap();
        assert_ne!(hook.permissions().mode() & 0o100, 0);
        assert!(!ran.exists(), "{name}");
        cloned += 1;
    }
    assert_eq!(cloned, 3);
}

#[test]
fn cancelling_a_clone_stops_a_running_smudge_filter() {
    if !isolated_case("cancelling_a_clone_stops_a_running_smudge_filter") {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", root.path()) };
    let started = root.path().join("filter-started");
    std::fs::write(
        root.path().join(".gitconfig"),
        format!(
            "[filter \"slow\"]\n\tclean = cat\n\tsmudge = \"touch {}; sleep 600\"\n",
            started.display()
        ),
    )
    .unwrap();
    let (source, _) = local_source(root.path(), &format!("{LOCAL_TRACKED_FILE} filter=slow\n"));
    let destination = root.path().join(DESTINATION_NAME);
    let process = clone_process(source.to_str().unwrap(), &destination, CloneDepthMode::Full);
    let cancel = process.cancel_handle();
    let watcher = std::thread::spawn(move || {
        let deadline = Instant::now() + CANCEL_DEADLINE;
        while !started.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        cancel.cancel();
        (started.exists(), Instant::now())
    });
    let completion = process.run(|_| {}).unwrap();
    let (filter_ran, cancelled) = watcher.join().unwrap();
    assert!(filter_ran);
    assert!(cancelled.elapsed() < CANCEL_DEADLINE);
    assert_eq!(completion, CloneCompletion::Cancelled);
    assert!(!destination.exists());
}

#[test]
fn a_clone_writes_files_in_their_working_tree_encoding() {
    let utf_16 = |mark: &[u8], bytes: fn(u16) -> [u8; 2]| {
        [mark, &LOCAL_TRACKED_CONTENT.encode_utf16().flat_map(bytes).collect::<Vec<_>>()].concat()
    };
    let mut cases = 0;
    for (label, expected) in [
        ("UTF-16LE-BOM", utf_16(&[0xff, 0xfe], u16::to_le_bytes)),
        ("UTF-16BE", utf_16(&[], u16::to_be_bytes)),
        ("UTF-32LE", LOCAL_TRACKED_CONTENT.bytes().flat_map(|byte| [byte, 0, 0, 0]).collect()),
        ("ISO-8859-1", LOCAL_TRACKED_CONTENT.as_bytes().to_vec()),
    ] {
        let root = tempfile::tempdir().unwrap();
        let attributes = format!("{LOCAL_TRACKED_FILE} working-tree-encoding={label}\n");
        let (source, _) = local_source(root.path(), &attributes);
        let destination = root.path().join(DESTINATION_NAME);
        let completion =
            clone_process(source.to_str().unwrap(), &destination, CloneDepthMode::Full)
                .run(|_| {})
                .unwrap();
        assert!(
            matches!(&completion, CloneCompletion::Succeeded { checkout_failure: None, .. }),
            "{label}: {completion:?}"
        );
        assert_eq!(std::fs::read(destination.join(LOCAL_TRACKED_FILE)).unwrap(), expected);
        let index = git2::Repository::open(&destination).unwrap().index().unwrap();
        let entry = index.get_path(Path::new(LOCAL_TRACKED_FILE), 0).unwrap();
        assert_eq!(
            entry.id,
            git2::Oid::hash_object(git2::ObjectType::Blob, LOCAL_TRACKED_CONTENT.as_bytes())
                .unwrap()
        );
        cases += 1;
    }
    assert_eq!(cases, 4);

    let root = tempfile::tempdir().unwrap();
    let attributes = format!("{LOCAL_TRACKED_FILE} working-tree-encoding=no-such-encoding\n");
    let (source, _) = local_source(root.path(), &attributes);
    let completion = clone_process(
        source.to_str().unwrap(),
        &root.path().join(DESTINATION_NAME),
        CloneDepthMode::Full,
    )
    .run(|_| {})
    .unwrap();
    let CloneCompletion::Succeeded { checkout_failure: Some(failure), .. } = &completion else {
        panic!("{completion:?}");
    };
    let detail = failure.detail.as_ref().unwrap();
    assert!(detail.as_str().contains("no-such-encoding"), "{}", detail.as_str());
}

const ISOLATED_CASE_ENV: &str = "GITVANE_CLONE_PROCESS_TEST";

fn isolated_case(name: &str) -> bool {
    if std::env::var(ISOLATED_CASE_ENV).as_deref() == Ok(name) {
        return true;
    }
    let full_name = format!("clone_process::{name}");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &full_name, "--test-threads=1"])
        .env(ISOLATED_CASE_ENV, name)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(&format!("test {full_name} ... ok")));
    false
}
