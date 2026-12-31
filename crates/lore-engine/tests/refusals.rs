use shared_errors::{Error, LoreRefusal};

fn refusal_of(root: &std::path::Path) -> LoreRefusal {
    match lore_engine::history(root, 1) {
        Err(Error::Lore { refusal, .. }) => refusal,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_folder_without_an_instance_is_unreadable() {
    let fixture = tempfile::tempdir().unwrap();

    assert_eq!(refusal_of(fixture.path()), LoreRefusal::Unreadable);
}

#[test]
fn an_instance_without_its_local_store_is_not_on_this_computer() {
    let fixture = tempfile::tempdir().unwrap();
    let control = fixture.path().join(".lore");
    std::fs::create_dir(&control).unwrap();
    std::fs::write(control.join("id"), [1_u8; 16]).unwrap();
    std::fs::write(control.join("config.toml"), "").unwrap();

    assert_eq!(refusal_of(fixture.path()), LoreRefusal::NotOnThisComputer);
    assert!(!control.join("immutable").exists());
    assert!(!control.join("instance").exists());
}
