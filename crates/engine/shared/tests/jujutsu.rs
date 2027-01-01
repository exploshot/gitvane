use engine_shared::hidden_git_directory;
use shared_errors::{Error, JujutsuRefusal};
use std::path::Path;

fn store(root: &Path, target: &str) {
    let store = root.join(".jj/repo/store");
    std::fs::create_dir_all(store.join("git")).unwrap();
    std::fs::write(store.join("git_target"), target).unwrap();
}

fn list(main: &Path, place: &str) {
    let index = main.join(".jj/repo/workspace_store/index");
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    let length = u8::try_from(place.len()).unwrap();
    let mut listed = vec![0x0a, length + 2, 0x12, length];
    listed.extend_from_slice(place.as_bytes());
    std::fs::write(index, listed).unwrap();
}

fn refuses(folder: &Path) -> bool {
    matches!(
        hidden_git_directory(folder),
        Err(Error::Jujutsu { refusal: JujutsuRefusal::UnsupportedStore, .. })
    )
}

#[test]
fn only_a_git_folder_of_the_same_repository_is_opened_behind_jujutsu() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let [main, second, other] = ["main", "second", "other"].map(|name| root.join(name));
    assert_eq!(hidden_git_directory(&main).unwrap(), None);
    store(&main, "git");
    let hidden = main.join(".jj/repo/store/git");
    assert_eq!(hidden_git_directory(&main).unwrap(), Some(hidden.clone()));

    std::fs::create_dir_all(second.join(".jj")).unwrap();
    std::fs::write(second.join(".jj/repo"), "../../main/.jj/repo").unwrap();
    assert!(refuses(&second));
    list(&main, "../../../elsewhere");
    assert!(refuses(&second));
    list(&main, "../../../second");
    assert_eq!(hidden_git_directory(&second).unwrap(), Some(hidden));

    std::fs::create_dir(main.join(".git")).unwrap();
    store(&main, "../../../.git");
    assert_eq!(hidden_git_directory(&main).unwrap(), None);
    assert_eq!(hidden_git_directory(&second).unwrap(), Some(main.join(".git")));

    store(&other, "../../../../main/.git");
    assert!(refuses(&other));
}
