use std::fs;
use std::num::NonZeroU32;

use shared_errors::{AgentRunError, Error, MicroVmRefusal};
use shared_types::account_registry::{AccountId, AccountToolKind};
use store::account_disk::{
    AccountDisk, BUILD_CACHES_KEPT, BuildCacheDisk, FIRST_SIGN_IN, renewal_number, signed_in,
    signed_in_numbers, unused_number,
};

const DISK_BYTES: u64 = 4096;
const ACCOUNT: &str = "00000000-0000-0000-0000-000000000001";
const SECOND_SIGN_IN: NonZeroU32 = FIRST_SIGN_IN.saturating_add(1);

#[test]
fn every_tool_and_number_has_its_own_files_and_the_old_antigravity_names_stay() {
    let root = tempfile::tempdir().expect("root");
    let cases = [
        (AccountToolKind::ClaudeCode, "claude"),
        (AccountToolKind::Codex, "codex"),
        (AccountToolKind::Antigravity, "antigravity"),
    ];
    for (tool, prefix) in cases {
        for (number, suffix) in [(FIRST_SIGN_IN, ""), (SECOND_SIGN_IN, "-2")] {
            let disk = AccountDisk::lease(root.path(), tool, number, DISK_BYTES).expect("disk");
            disk.record_sign_in().expect("signed in");
            assert_eq!(disk.path(), root.path().join(format!("{prefix}-account{suffix}.ext4")));
            assert!(root.path().join(format!("{prefix}-signed-in{suffix}")).is_file());
        }
        assert_eq!(
            signed_in_numbers(root.path(), tool).expect("numbers"),
            [FIRST_SIGN_IN, SECOND_SIGN_IN]
        );
    }
}

#[test]
fn a_run_takes_a_free_sign_in_and_is_told_why_none_is() {
    let root = tempfile::tempdir().expect("root");
    let account = AccountId::try_from(ACCOUNT.to_owned()).expect("account");
    let tool = AccountToolKind::Codex;
    let free = || AccountDisk::lease_free(root.path(), &account, tool, DISK_BYTES);
    assert!(matches!(
        free(),
        Err(Error::AgentRun { reason: AgentRunError::VmSignInRequired { .. } })
    ));
    assert_eq!(unused_number(root.path(), tool).expect("unused"), Some(FIRST_SIGN_IN));
    for number in [FIRST_SIGN_IN, SECOND_SIGN_IN] {
        AccountDisk::lease(root.path(), tool, number, DISK_BYTES)
            .expect("disk")
            .record_sign_in()
            .expect("signed in");
    }
    let first = free().expect("first sign-in");
    assert!(matches!(
        AccountDisk::lease(root.path(), tool, FIRST_SIGN_IN, DISK_BYTES),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::AccountDiskInUse, .. })
    ));
    let second = free().expect("second sign-in");
    assert_ne!(first.path(), second.path());
    assert!(matches!(
        free(),
        Err(Error::AgentRun { reason: AgentRunError::VmSignInsInUse { .. } })
    ));
    first.delete().expect("sign out");
    assert_eq!(signed_in_numbers(root.path(), tool).expect("numbers"), [SECOND_SIGN_IN]);
    assert_eq!(unused_number(root.path(), tool).expect("unused"), Some(FIRST_SIGN_IN));
}

#[test]
fn signing_in_again_fills_an_ended_second_sign_in() {
    let root = tempfile::tempdir().expect("root");
    let tool = AccountToolKind::Codex;
    let first = AccountDisk::lease(root.path(), tool, FIRST_SIGN_IN, DISK_BYTES).expect("disk");
    first.record_sign_in().expect("signed in");
    drop(first);
    assert_eq!(renewal_number(root.path(), tool).expect("number"), FIRST_SIGN_IN);
    drop(AccountDisk::lease(root.path(), tool, SECOND_SIGN_IN, DISK_BYTES).expect("disk"));
    assert_eq!(renewal_number(root.path(), tool).expect("number"), SECOND_SIGN_IN);
}

#[test]
fn a_reconnect_replaces_the_present_sign_in_only_once_it_is_recorded() {
    let root = tempfile::tempdir().expect("root");
    let tool = AccountToolKind::Antigravity;
    let disk = AccountDisk::lease(root.path(), tool, FIRST_SIGN_IN, DISK_BYTES).expect("disk");
    let account = disk.path().to_path_buf();
    fs::write(&account, vec![b'a'; DISK_BYTES as usize]).expect("old sign-in");
    disk.record_sign_in().expect("signed in");
    drop(disk);
    let kept = |expected: u8| fs::read(&account).expect("account disk").first() == Some(&expected);

    for (written, record, expected) in [(b'b', false, b'a'), (b'c', true, b'c')] {
        let attempt = AccountDisk::lease_sign_in(root.path(), tool, FIRST_SIGN_IN, DISK_BYTES)
            .expect("attempt");
        let staged = attempt.path().to_path_buf();
        assert_ne!(staged, account);
        fs::write(&staged, vec![written; DISK_BYTES as usize]).expect("new sign-in");
        if record {
            attempt.record_sign_in().expect("replaced");
        }
        attempt.discard_attempt().expect("attempt ended");
        assert!(!staged.exists() && kept(expected));
        assert!(signed_in(root.path(), tool, FIRST_SIGN_IN).expect("still signed in"));
    }
}

#[test]
fn a_build_cache_disk_has_one_user_and_only_the_newest_are_kept() {
    let root = tempfile::tempdir().expect("root");
    let lease = |key: &str| BuildCacheDisk::lease(root.path(), key, DISK_BYTES).expect("lease");
    let held = lease("aa").expect("first");
    assert!(lease("aa").is_none());
    let keys = ["bb", "cc", "dd", "ee"];
    assert!(keys.len() > BUILD_CACHES_KEPT);
    for key in keys {
        drop(lease(key).expect("disk"));
    }
    let disks = std::fs::read_dir(held.path().parent().expect("directory"))
        .expect("entries")
        .filter(|entry| {
            entry.as_ref().expect("entry").path().extension().is_some_and(|name| name == "ext4")
        })
        .count();
    assert_eq!(disks, BUILD_CACHES_KEPT + 1);
    assert!(held.path().is_file());
    assert!(BuildCacheDisk::lease(root.path(), "../aa", DISK_BYTES).is_err());
}

#[test]
fn a_build_cache_disk_counts_what_it_already_holds_against_the_free_space() {
    let root = tempfile::tempdir().expect("root");
    let room =
        |bytes, beside| BuildCacheDisk::has_room(root.path(), "aa", bytes, beside).expect("space");
    assert!(room(DISK_BYTES, 0));
    assert!(!room(u64::MAX, 0));
    assert!(!room(DISK_BYTES, u64::MAX));
}
