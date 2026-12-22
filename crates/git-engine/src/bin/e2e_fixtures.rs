use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process,
};

use git2::{Oid, Repository, RepositoryInitOptions, RepositoryOpenFlags, Signature, Time};
use serde::Serialize;
use shared_errors::Error;

type Result<T> = std::result::Result<T, Error>;

const SMALL_COMMITS: usize = 8;
const SMALL_FILES: usize = 600;
const MEDIUM_COMMITS: usize = 10_000;
const MEDIUM_BRANCHES: usize = 50;
const LARGE_MINIMUM_COMMITS: usize = 1_186_094;
const SMALL_ARGUMENT_COUNT: usize = 3;
const SNAPSHOT_ARGUMENT_COUNT: usize = 4;
const DESTINATION_ARGUMENT: usize = 2;
const SNAPSHOT_DESTINATION_ARGUMENT: usize = 3;
const FILE_MODE: i32 = 0o100644;
const FIRST_COMMIT: usize = 1;
const INITIAL_SEQUENCE: usize = 0;
const TIMESTAMP_START: i64 = 1_700_000_000;
const MAIN_REF: &str = "refs/heads/main";
const AUTHOR_NAME: &str = "GitVane E2E";
const AUTHOR_EMAIL: &str = "e2e@example.invalid";
const CONFLICT_FILE: &str = "conflict.txt";
const MANIFEST_FILE: &str = "gitvane-e2e-fixture.json";
const REFERENCE_MESSAGE: &str = "GitVane E2E fixture";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FixtureManifest {
    scale: &'static str,
    commits: usize,
    branches: usize,
    files: Option<usize>,
    conflict_pairs: Option<usize>,
    object_files: Option<usize>,
    head: String,
}

fn git<T>(operation: &'static str, result: std::result::Result<T, git2::Error>) -> Result<T> {
    result.map_err(|error| Error::Git { operation, detail: error.message().to_string() })
}

fn io<T>(operation: &'static str, path: &Path, result: std::io::Result<T>) -> Result<T> {
    result.map_err(|error| Error::Repo {
        operation,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn output_path(args: &[OsString], index: usize) -> Result<PathBuf> {
    args.get(index).map(PathBuf::from).ok_or(invalid("missing fixture output directory"))
}

fn create_directory(path: &Path) -> Result<()> {
    io("create fixture directory", path, fs::create_dir(path))
}

fn initialize(path: &Path, bare: bool) -> Result<Repository> {
    create_directory(path)?;
    let mut options = RepositoryInitOptions::new();
    options.bare(bare).no_reinit(true);
    git("initial head", options.initial_head("main"))?;
    git("initialize fixture", Repository::init_opts(path, &options))
}

fn signature(sequence: usize) -> Result<Signature<'static>> {
    let time = Time::new(TIMESTAMP_START + sequence as i64, 0);
    git("fixture signature", Signature::new(AUTHOR_NAME, AUTHOR_EMAIL, &time))
}

fn commit_tree(
    repository: &Repository,
    tree_oid: Oid,
    parent: Option<Oid>,
    message: &str,
    sequence: usize,
) -> Result<Oid> {
    let tree = git("find fixture tree", repository.find_tree(tree_oid))?;
    let parent_commit =
        parent.map(|oid| git("find fixture parent", repository.find_commit(oid))).transpose()?;
    let parent_refs: Vec<_> = parent_commit.iter().collect();
    let author = signature(sequence)?;
    git(
        "create fixture commit",
        repository.commit(None, &author, &author, message, &tree, &parent_refs),
    )
}

fn commit_file(
    repository: &Repository,
    parent: Oid,
    filename: &str,
    content: &str,
    message: &str,
    sequence: usize,
) -> Result<Oid> {
    let parent_commit = git("find fixture parent", repository.find_commit(parent))?;
    let parent_tree = git("find fixture parent tree", parent_commit.tree())?;
    let mut builder =
        git("create fixture tree builder", repository.treebuilder(Some(&parent_tree)))?;
    let blob = git("write fixture blob", repository.blob(content.as_bytes()))?;
    git("insert fixture tree entry", builder.insert(filename, blob, FILE_MODE))?;
    let tree = git("write fixture tree", builder.write())?;
    commit_tree(repository, tree, Some(parent), message, sequence)
}

fn finish_checkout(repository: &Repository, head: Oid) -> Result<()> {
    let checkout = git2::build::CheckoutBuilder::new();
    git(
        "write fixture main reference",
        repository.reference(MAIN_REF, head, false, REFERENCE_MESSAGE),
    )?;
    git("set fixture head", repository.set_head(MAIN_REF))?;
    git(
        "checkout fixture head",
        git_engine::require_unfiltered_checkout(repository, None, None, &checkout)?
            .checkout_head(None),
    )
}

fn branch_count(repository: &Repository) -> Result<usize> {
    let mut references = git("list fixture branches", repository.references_glob("refs/heads/*"))?;
    references.try_fold(INITIAL_SEQUENCE, |count, reference| {
        git("read fixture branch", reference).map(|_| count + FIRST_COMMIT)
    })
}

fn reachable_commit_count(repository: &Repository) -> Result<usize> {
    let mut walk = git("create fixture revwalk", repository.revwalk())?;
    let references = git("list fixture references", repository.references())?;
    let mut reference_count = INITIAL_SEQUENCE;
    for reference in references {
        git("read fixture reference", reference)?;
        reference_count += FIRST_COMMIT;
    }
    if reference_count == INITIAL_SEQUENCE {
        return Err(invalid("fixture has no references"));
    }
    git("walk fixture references", walk.push_glob("refs/*"))?;
    git("walk fixture head", walk.push_head())?;
    walk.try_fold(INITIAL_SEQUENCE, |count, oid| {
        git("read fixture commit", oid).map(|_| count + FIRST_COMMIT)
    })
}

fn publish(repository: &Repository, manifest: &FixtureManifest) -> Result<()> {
    let json = serde_json::to_string_pretty(manifest).map_err(|error| Error::Repo {
        operation: "serialize fixture manifest",
        path: None,
        detail: error.to_string(),
    })?;
    let path = repository.path().join(MANIFEST_FILE);
    io("write fixture manifest", &path, fs::write(&path, format!("{json}\n")))?;
    println!("{json}");
    Ok(())
}

fn small(path: &Path) -> Result<()> {
    let repository = initialize(path, false)?;
    let mut builder = git("create fixture tree builder", repository.treebuilder(None))?;
    for index in INITIAL_SEQUENCE..SMALL_FILES {
        let filename = format!("file-{index:04}.txt");
        let content = format!("GitVane fixture file {index:04}\n");
        let blob = git("write fixture blob", repository.blob(content.as_bytes()))?;
        git("insert fixture tree entry", builder.insert(filename.as_str(), blob, FILE_MODE))?;
    }
    let root_tree = git("write fixture tree", builder.write())?;
    let mut head = commit_tree(&repository, root_tree, None, "small 0000", INITIAL_SEQUENCE)?;
    for index in FIRST_COMMIT..SMALL_COMMITS {
        let content = format!("GitVane fixture revision {index:04}\n");
        head = commit_file(
            &repository,
            head,
            "file-0000.txt",
            &content,
            &format!("small {index:04}"),
            index,
        )?;
    }
    finish_checkout(&repository, head)?;
    let files = git(
        "read fixture head tree",
        git("read fixture head", repository.find_commit(head))?.tree(),
    )?
    .len();
    let manifest = FixtureManifest {
        scale: "small",
        commits: reachable_commit_count(&repository)?,
        branches: branch_count(&repository)?,
        files: Some(files),
        conflict_pairs: None,
        object_files: None,
        head: head.to_string(),
    };
    if manifest.commits != SMALL_COMMITS
        || manifest.branches != FIRST_COMMIT
        || files != SMALL_FILES
    {
        return Err(invalid("small fixture population does not match its contract"));
    }
    publish(&repository, &manifest)
}

fn medium(path: &Path) -> Result<()> {
    let repository = initialize(path, false)?;
    let blob = git("write fixture root blob", repository.blob(b"base\n"))?;
    let mut builder = git("create fixture root tree", repository.treebuilder(None))?;
    git("insert fixture root entry", builder.insert(CONFLICT_FILE, blob, FILE_MODE))?;
    let tree = git("write fixture root tree", builder.write())?;
    let mut head = commit_tree(&repository, tree, None, "medium 00000", INITIAL_SEQUENCE)?;
    let main_steps = MEDIUM_COMMITS - MEDIUM_BRANCHES;
    let interval = main_steps / MEDIUM_BRANCHES;
    let mut side_branches = INITIAL_SEQUENCE;
    let mut next_branch_step = interval;
    for step in FIRST_COMMIT..=main_steps {
        if step == next_branch_step && side_branches + FIRST_COMMIT < MEDIUM_BRANCHES {
            side_branches += FIRST_COMMIT;
            next_branch_step += interval;
            let branch_name = format!("fixture-{side_branches:02}");
            let side = commit_file(
                &repository,
                head,
                CONFLICT_FILE,
                &format!("side {side_branches:02}\n"),
                &format!("side {side_branches:02}"),
                step + side_branches - FIRST_COMMIT,
            )?;
            let side_commit = git("find fixture side commit", repository.find_commit(side))?;
            git("write fixture side branch", repository.branch(&branch_name, &side_commit, false))?;
        }
        head = commit_file(
            &repository,
            head,
            CONFLICT_FILE,
            &format!("main {step:05}\n"),
            &format!("medium {step:05}"),
            step + side_branches,
        )?;
    }
    finish_checkout(&repository, head)?;
    let manifest = FixtureManifest {
        scale: "medium",
        commits: reachable_commit_count(&repository)?,
        branches: branch_count(&repository)?,
        files: None,
        conflict_pairs: Some(side_branches),
        object_files: None,
        head: head.to_string(),
    };
    if manifest.commits != MEDIUM_COMMITS
        || manifest.branches != MEDIUM_BRANCHES
        || side_branches != MEDIUM_BRANCHES - FIRST_COMMIT
    {
        return Err(invalid("medium fixture population does not match its contract"));
    }
    publish(&repository, &manifest)
}

fn copy_objects(source: &Path, destination: &Path) -> Result<usize> {
    let mut directories = vec![(source.to_path_buf(), destination.to_path_buf())];
    let mut files = INITIAL_SEQUENCE;
    while let Some((source_directory, destination_directory)) = directories.pop() {
        io(
            "create object directory",
            &destination_directory,
            fs::create_dir_all(&destination_directory),
        )?;
        for entry in
            io("read source object directory", &source_directory, fs::read_dir(&source_directory))?
        {
            let entry = io("read source object entry", &source_directory, entry)?;
            let source_path = entry.path();
            let destination_path = destination_directory.join(entry.file_name());
            let kind = io("inspect source object", &source_path, entry.file_type())?;
            if kind.is_dir() {
                directories.push((source_path, destination_path));
            } else if kind.is_file() {
                match fs::hard_link(&source_path, &destination_path) {
                    Ok(()) => {}
                    Err(_) => {
                        io(
                            "copy source object",
                            &destination_path,
                            fs::copy(&source_path, &destination_path),
                        )?;
                    }
                }
                files += FIRST_COMMIT;
            } else {
                return Err(invalid("source object database contains a non-file entry"));
            }
        }
    }
    if files == INITIAL_SEQUENCE {
        return Err(invalid("source object database is empty"));
    }
    Ok(files)
}

fn snapshot(
    source_path: &Path,
    destination_path: &Path,
    minimum: usize,
    scale: &'static str,
) -> Result<()> {
    let source = git(
        "open fixture source",
        Repository::open_ext(
            source_path,
            RepositoryOpenFlags::NO_SEARCH,
            std::iter::empty::<&Path>(),
        ),
    )?;
    let source_count = reachable_commit_count(&source)?;
    if source_count < minimum {
        return Err(invalid(format!(
            "source has {source_count} reachable commits; {scale} requires at least {minimum}"
        )));
    }
    let source_common =
        io("resolve source git directory", source.commondir(), source.commondir().canonicalize())?;
    let source_objects = source_common.join("objects");
    if io("inspect source objects", &source_objects, fs::symlink_metadata(&source_objects))?
        .file_type()
        .is_symlink()
    {
        return Err(invalid("source object database cannot be a symlink"));
    }
    if source_objects.join("info/alternates").exists() {
        return Err(invalid("source object database uses alternates"));
    }
    let parent = match destination_path.parent() {
        Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
        Some(parent) => parent,
        None => return Err(invalid("destination has no parent")),
    };
    let parent = io("resolve destination parent", parent, parent.canonicalize())?;
    if parent.starts_with(&source_common) {
        return Err(invalid("destination cannot be inside the source git directory"));
    }
    if let Some(workdir) = source.workdir() {
        let workdir = io("resolve source worktree", workdir, workdir.canonicalize())?;
        if parent.starts_with(workdir) {
            return Err(invalid("destination cannot be inside the source worktree"));
        }
    }
    let repository = initialize(destination_path, true)?;
    let object_files = copy_objects(&source_objects, &repository.commondir().join("objects"))?;
    let mut refs = Vec::new();
    for reference in git("list source references", source.references())? {
        let reference = git("read source reference", reference)?;
        let name = git("read source reference name", reference.name())?;
        let resolved = git("resolve source reference", reference.resolve())?;
        let oid = resolved.target().ok_or(invalid("source reference has no target"))?;
        refs.push((name.to_string(), oid));
    }
    refs.sort_by(|left, right| left.0.cmp(&right.0));
    if refs.is_empty() {
        return Err(invalid("source repository has no references"));
    }
    for (name, oid) in refs {
        git(
            "snapshot source reference",
            repository.reference(&name, oid, false, REFERENCE_MESSAGE),
        )?;
    }
    let source_head = git("read source head", source.head())?;
    let head_oid = git("peel source head", source_head.peel_to_commit())?.id();
    if source_head.is_branch() {
        let name = git("read source head name", source_head.name())?;
        git("set snapshot head", repository.set_head(name))?;
    } else {
        git("set detached snapshot head", repository.set_head_detached(head_oid))?;
    }
    let manifest = FixtureManifest {
        scale,
        commits: reachable_commit_count(&repository)?,
        branches: branch_count(&repository)?,
        files: None,
        conflict_pairs: None,
        object_files: Some(object_files),
        head: head_oid.to_string(),
    };
    if manifest.commits != source_count {
        return Err(invalid("snapshot reachable commit count differs from source"));
    }
    publish(&repository, &manifest)
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().collect();
    let command = args
        .get(FIRST_COMMIT)
        .and_then(|value| value.to_str())
        .ok_or(invalid("expected small, medium, snapshot, or large"))?;
    match (command, args.len()) {
        ("small", SMALL_ARGUMENT_COUNT) => small(&output_path(&args, DESTINATION_ARGUMENT)?),
        ("medium", SMALL_ARGUMENT_COUNT) => medium(&output_path(&args, DESTINATION_ARGUMENT)?),
        ("snapshot", SNAPSHOT_ARGUMENT_COUNT) => snapshot(
            &output_path(&args, DESTINATION_ARGUMENT)?,
            &output_path(&args, SNAPSHOT_DESTINATION_ARGUMENT)?,
            FIRST_COMMIT,
            "snapshot",
        ),
        ("large", SNAPSHOT_ARGUMENT_COUNT) => snapshot(
            &output_path(&args, DESTINATION_ARGUMENT)?,
            &output_path(&args, SNAPSHOT_DESTINATION_ARGUMENT)?,
            LARGE_MINIMUM_COMMITS,
            "large",
        ),
        _ => {
            Err(invalid("usage: e2e_fixtures small|medium OUTPUT or snapshot|large SOURCE OUTPUT"))
        }
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        process::exit(1);
    }
}
