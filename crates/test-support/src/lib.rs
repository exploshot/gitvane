use std::path::Path;
use std::sync::Once;

use git2::{ConfigLevel, Repository};

const NO_CONFIG_SEARCH_PATH: &str = "";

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
