use std::collections::BTreeSet;

use diesel::sql_types::{BigInt, Text};
use diesel::{RunQueryDsl, sql_query};
use shared_types::provider::ProviderKind;
use shared_types::{ReviewAnalysisScope, ReviewNodeId};
use store::{
    MAX_REVIEW_MARKS_PER_PR, RETAINED_REVIEW_MARK_HEADS, clear_review_mark, list_review_marks,
    prune_review_marks, set_review_mark,
};

use crate::sql_support::{
    open_in, provider_account, provider_repository, pull_request, scratch, seed_chain, seeded_id,
    seeded_oid,
};

const FIRST_HEAD: &str = "1111111111111111111111111111111111111111";
const SECOND_HEAD: &str = "2222222222222222222222222222222222222222";
const THIRD_HEAD: &str = "3333333333333333333333333333333333333333";
const ACCOUNT_B_ID_SEED: &str = "c4";
const REPOSITORY_B_ID_SEED: &str = "d5";
const PULL_REQUEST_B_ID_SEED: &str = "e6";
const ACCOUNT_B_REMOTE_ID: &str = "account-b-remote";
const FILE_ID: &str = "file-a";
const SECOND_FILE_ID: &str = "file-b";
const THIRD_FILE_ID: &str = "file-c";
const FIXTURE_MARK_FLOOR: usize = 1;
const FIRST_ANCHOR: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND_ANCHOR: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SECTION_ID: &str = "section-stable";
const REVIEW_TARGET_REF: &str = "main";
const REVIEW_COMPARISON_DIGEST: &str =
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REVIEW_CANDIDATE_METADATA: &str = "{}";

fn scope(head: &str) -> ReviewAnalysisScope {
    ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: crate::sql_support::provider_account().id.as_str().to_owned(),
        provider_repository_id: crate::sql_support::provider_repository().id.as_str().to_owned(),
        pull_request_id: crate::sql_support::pull_request(&seeded_oid("11")).id.as_str().to_owned(),
        base_oid: seeded_oid("00").as_str().to_owned(),
        head_oid: head.to_owned(),
    }
}

fn file(id: &str) -> ReviewNodeId {
    ReviewNodeId::File { file_id: id.to_owned() }
}

fn section(file_id: &str) -> ReviewNodeId {
    ReviewNodeId::Section { file_id: file_id.to_owned(), section_id: SECTION_ID.to_owned() }
}

#[test]
fn section_mark_keeps_reviewed_head_identity_and_content_across_head_move() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("11"));
    let first = scope(FIRST_HEAD);
    set_review_mark(&mut connection, &first, &section(FILE_ID), Some(FIRST_ANCHOR))
        .expect("mark section");
    store::upsert_pull_request(&mut connection, &pull_request(&seeded_oid("22")))
        .expect("head advanced");
    let second = scope(SECOND_HEAD);
    let prior = list_review_marks(&mut connection, &second).expect("older section mark");
    assert!(prior.older_head.len() >= FIXTURE_MARK_FLOOR);
    assert_eq!(prior.older_head.len(), 1);
    assert_eq!(prior.older_head[0].node_id, section(FILE_ID));
    assert_eq!(prior.older_head[0].content_anchor.as_deref(), Some(FIRST_ANCHOR));
    assert_eq!(prior.older_head[0].head_oid, FIRST_HEAD);
    set_review_mark(&mut connection, &second, &section(SECOND_FILE_ID), Some(SECOND_ANCHOR))
        .expect("mark same section in another file");
    let current = list_review_marks(&mut connection, &second).expect("current mark");
    assert!(current.current.len() >= FIXTURE_MARK_FLOOR);
    assert_eq!(current.current.len(), 1);
    assert_eq!(current.current[0].node_id, section(SECOND_FILE_ID));
    assert_eq!(current.current[0].content_anchor.as_deref(), Some(SECOND_ANCHOR));
    clear_review_mark(&mut connection, &second, &section(SECOND_FILE_ID))
        .expect("clear current file mark");
    let cleared = list_review_marks(&mut connection, &second).expect("cleared marks");
    assert!(cleared.current.is_empty());
    assert_eq!(cleared.older_head, prior.older_head);
}

#[test]
fn mark_survives_reopen_and_clear_deletes_row() {
    let directory = scratch();
    let scope = scope(FIRST_HEAD);
    {
        let mut connection = open_in(directory.path());
        seed_chain(&mut connection, &seeded_oid("11"));
        set_review_mark(&mut connection, &scope, &file(FILE_ID), None).expect("mark written");
    }
    let mut reopened = open_in(directory.path());
    let listed = list_review_marks(&mut reopened, &scope).expect("marks read");
    assert!(listed.current.len() >= FIXTURE_MARK_FLOOR);
    assert_eq!(listed.current[0].node_id, file(FILE_ID));
    clear_review_mark(&mut reopened, &scope, &file(FILE_ID)).expect("mark cleared");
    assert!(list_review_marks(&mut reopened, &scope).expect("marks read").current.is_empty());
}

#[test]
fn marks_for_account_a_are_never_served_to_account_b() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("11"));
    let owner = scope(FIRST_HEAD);
    set_review_mark(&mut connection, &owner, &file(FILE_ID), None).expect("owner mark");
    let fixture = list_review_marks(&mut connection, &owner).expect("owner marks");
    assert!(fixture.current.len() >= FIXTURE_MARK_FLOOR);
    let mut account_b = provider_account();
    account_b.id = seeded_id(ACCOUNT_B_ID_SEED);
    account_b.remote_account_id = ACCOUNT_B_REMOTE_ID.to_owned();
    store::upsert_provider_account(&mut connection, &account_b).expect("account b");
    let mut repository_b = provider_repository();
    repository_b.id = seeded_id(REPOSITORY_B_ID_SEED);
    repository_b.provider_account_id = account_b.id.clone();
    store::upsert_provider_repository(&mut connection, &repository_b).expect("repository b");
    let mut pull_request_b = pull_request(&seeded_oid("11"));
    pull_request_b.id = seeded_id(PULL_REQUEST_B_ID_SEED);
    pull_request_b.provider_repository_id = repository_b.id.clone();
    store::upsert_pull_request(&mut connection, &pull_request_b).expect("pull request b");
    let mut other = owner.clone();
    other.provider_account_id = account_b.id.as_str().to_owned();
    other.provider_repository_id = repository_b.id.as_str().to_owned();
    other.pull_request_id = pull_request_b.id.as_str().to_owned();
    let isolated = list_review_marks(&mut connection, &other).expect("account b marks");
    assert!(isolated.current.is_empty());
    assert!(isolated.older_head.is_empty());
}

#[test]
fn head_change_separates_current_and_older_marks() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("11"));
    set_review_mark(&mut connection, &scope(FIRST_HEAD), &file(FILE_ID), None).expect("first mark");
    store::upsert_pull_request(&mut connection, &pull_request(&seeded_oid("22")))
        .expect("head advanced");
    let second = scope(SECOND_HEAD);
    let older = list_review_marks(&mut connection, &second).expect("older marks");
    assert!(older.older_head.len() >= FIXTURE_MARK_FLOOR);
    assert!(older.current.is_empty());
    set_review_mark(&mut connection, &second, &file(SECOND_FILE_ID), None).expect("second mark");
    let listed = list_review_marks(&mut connection, &second).expect("marks");
    assert_eq!(listed.current.len(), 1);
    assert_eq!(listed.older_head.len(), 1);
}

#[test]
fn stale_scope_cannot_advance_review_mark_head() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("11"));
    let stale = scope(seeded_oid("11").as_str());
    sql_query("INSERT INTO pull_request_review_comparison (pull_request_id, provider_account_id, provider_repository_id, target_provider_repository_id, target_ref, target_tip_oid, head_oid, effective_base_oid, reconciliation_digest, candidate_metadata, captured_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
        .bind::<Text, _>(&stale.pull_request_id)
        .bind::<Text, _>(&stale.provider_account_id)
        .bind::<Text, _>(&stale.provider_repository_id)
        .bind::<Text, _>(&stale.provider_repository_id)
        .bind::<Text, _>(REVIEW_TARGET_REF)
        .bind::<Text, _>(&stale.base_oid)
        .bind::<Text, _>(&stale.head_oid)
        .bind::<Text, _>(&stale.base_oid)
        .bind::<Text, _>(REVIEW_COMPARISON_DIGEST)
        .bind::<Text, _>(REVIEW_CANDIDATE_METADATA)
        .bind::<BigInt, _>(1_i64)
        .execute(&mut connection)
        .expect("comparison scope recorded");
    store::upsert_pull_request(&mut connection, &pull_request(&seeded_oid("22")))
        .expect("head advanced");
    let result =
        store::set_review_mark_for_current_scope(&mut connection, &stale, &file(FILE_ID), None);
    assert!(matches!(result, Err(shared_errors::Error::Validation { .. })));
}

#[test]
fn prune_retains_only_current_and_previous_heads() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("11"));
    set_review_mark(&mut connection, &scope(FIRST_HEAD), &file(FILE_ID), None).expect("first mark");
    store::upsert_pull_request(&mut connection, &pull_request(&seeded_oid("22")))
        .expect("second head");
    set_review_mark(&mut connection, &scope(SECOND_HEAD), &file(SECOND_FILE_ID), None)
        .expect("second mark");
    store::upsert_pull_request(&mut connection, &pull_request(&seeded_oid("33")))
        .expect("third head");
    let third = scope(THIRD_HEAD);
    set_review_mark(&mut connection, &third, &file(THIRD_FILE_ID), None).expect("third mark");
    let listed = list_review_marks(&mut connection, &third).expect("marks");
    assert!(listed.current.len() >= FIXTURE_MARK_FLOOR);
    assert_eq!(listed.older_head.len(), 1);
    assert_eq!(listed.older_head[0].head_oid, SECOND_HEAD);
    let retained_heads: BTreeSet<&str> = listed
        .current
        .iter()
        .chain(&listed.older_head)
        .map(|mark| mark.head_oid.as_str())
        .collect();
    assert!(retained_heads.len() >= FIXTURE_MARK_FLOOR);
    assert!(retained_heads.len() <= RETAINED_REVIEW_MARK_HEADS);
    assert_eq!(prune_review_marks(&mut connection, &third).expect("prune"), 0);
    assert!(
        MAX_REVIEW_MARKS_PER_PR >= listed.current.len() as i64 + listed.older_head.len() as i64
    );
}

#[test]
fn remarking_same_node_at_same_head_keeps_one_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("11"));
    let current = scope(FIRST_HEAD);
    set_review_mark(&mut connection, &current, &file(FILE_ID), None).expect("first mark");
    set_review_mark(&mut connection, &current, &file(FILE_ID), None).expect("same mark");
    let listed = list_review_marks(&mut connection, &current).expect("marks");
    assert!(listed.current.len() >= FIXTURE_MARK_FLOOR);
    assert_eq!(listed.current.len(), 1);
}

#[test]
fn clearing_section_mark_preserves_same_section_in_another_file() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("11"));
    let current = scope(FIRST_HEAD);
    set_review_mark(&mut connection, &current, &section(FILE_ID), Some(FIRST_ANCHOR))
        .expect("first section mark");
    set_review_mark(&mut connection, &current, &section(SECOND_FILE_ID), Some(SECOND_ANCHOR))
        .expect("second section mark");
    let before = list_review_marks(&mut connection, &current).expect("both section marks");
    assert!(before.current.len() >= 2);
    assert_eq!(before.current.len(), 2);

    clear_review_mark(&mut connection, &current, &section(FILE_ID)).expect("first mark cleared");
    let after = list_review_marks(&mut connection, &current).expect("remaining section mark");
    assert!(!after.current.is_empty());
    assert_eq!(after.current.len(), 1);
    assert_eq!(after.current[0].node_id, section(SECOND_FILE_ID));
}
