use gitvane_core::password_manager::save_secret_to;
use gitvane_core::space_service::recovery_code_item;
use shared_errors::{Error, PasswordManagerError};
use team_docs::{SpaceId, Zeroizing};
use test_support::FakeOp;

const ACCOUNTS: &str = r#"[{"url":"a.1password.com","email":"ada@example.com","account_uuid":"A"},{"url":"b.1password.com","email":"ada@example.org","account_uuid":"B"}]"#;
const VAULTS: &str = r#"[{"id":"v1","name":"Private"},{"id":"v2","name":"Team"},{"id":"v3","name":"Twice"},{"id":"v4","name":"Twice"}]"#;
const SECOND: Option<&str> = Some("ada@example.org");

#[test]
fn a_named_vault_is_used_and_remembered_only_when_it_is_clear() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let op = FakeOp::default();
    op.write("accounts", ACCOUNTS);
    op.write("vaults", VAULTS);
    let programs = [op.directory()];
    let item = recovery_code_item(SpaceId::from_bytes([7; 16]), Zeroizing::new("code".to_owned()));
    let refusals = [
        (&programs[..0], SECOND, "Team", PasswordManagerError::Missing),
        (&programs[..], None, "Team", PasswordManagerError::UnknownAccount),
        (&programs[..], SECOND, "Other", PasswordManagerError::UnknownVault),
        (&programs[..], SECOND, "Twice", PasswordManagerError::UnknownVault),
    ];
    for (programs, account, vault, expected) in refusals {
        match save_secret_to(programs, &store, &item, account, vault) {
            Err(Error::PasswordManager { reason }) => assert_eq!(reason, expected),
            Err(other) => panic!("unexpected error: {other}"),
            Ok(_) => panic!("{vault} was accepted"),
        }
    }
    assert!(!op.has("input"));

    let saved = save_secret_to(&programs, &store, &item, SECOND, "Team").expect("saved");
    assert!(saved.not_remembered.is_none());
    assert!(op.recorded("arguments").contains("--vault=v2 --account=B"));
    let remembered = |account| store::get_password_vault(&store, account).expect("read");
    assert_eq!(remembered("B").as_deref(), Some("v2"));
    assert_eq!(remembered("A"), None);
}
