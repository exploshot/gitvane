use std::path::Path;
use std::sync::Once;

use git2::{ConfigLevel, Repository, Signature};

const NO_CONFIG_SEARCH_PATH: &str = "";
const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";
const HEAD_REF: &str = "HEAD";
const FIXTURE_AUTHOR_NAME: &str = "merge fixture";
const FIXTURE_AUTHOR_EMAIL: &str = "merge@example.invalid";
const FIXTURE_MESSAGE: &str = "fixture";
pub const TEST_AUTHOR_NAME: &str = "Test Author";
pub const TEST_AUTHOR_EMAIL: &str = "author@example.test";

static ISOLATE_CONFIG: Once = Once::new();

pub fn isolate_ambient_git_config() {
    ISOLATE_CONFIG.call_once(|| {
        for level in [ConfigLevel::System, ConfigLevel::Global, ConfigLevel::XDG] {
            unsafe {
                git2::opts::set_search_path(level, NO_CONFIG_SEARCH_PATH).unwrap();
            }
        }
    });
}

pub fn write_file(root: &Path, relative: &str, body: &str) {
    let target = root.join(relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(target, body).unwrap();
}

pub fn stage(repo: &Repository, path: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

pub fn signature(name: &str, email: &str) -> Signature<'static> {
    Signature::now(name, email).unwrap()
}

pub fn configure_identity(repo: &Repository, name: &str, email: &str) {
    let mut config = repo.config().unwrap();
    config.set_str(USER_NAME_KEY, name).unwrap();
    config.set_str(USER_EMAIL_KEY, email).unwrap();
}

pub fn commit_file_at(repo: &Repository, path: &str, content: &str) {
    let workdir = repo.workdir().unwrap();
    std::fs::write(workdir.join(path), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = signature(FIXTURE_AUTHOR_NAME, FIXTURE_AUTHOR_EMAIL);
    let parents = match repo.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let parent_refs = parents.iter().collect::<Vec<_>>();
    repo.commit(Some(HEAD_REF), &signature, &signature, FIXTURE_MESSAGE, &tree, &parent_refs)
        .unwrap();
}
