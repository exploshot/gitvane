mod sql_support;

use diesel::prelude::*;
use store::sql_schema::{
    draft_comment, provider_account, provider_repository, pull_request, pull_request_reviewer,
    pull_request_sync_state, repository, repository_provider_link, review_draft, saved_pr_view,
    saved_pr_view_preset_seed, worktree,
};
use store::SQL_TABLE_NAMES;

use crate::sql_support::{open_in, scratch, user_table_names};

const ZERO_ROWS: i64 = 0;

#[test]
fn every_declared_column_survives_the_applied_migrations() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut covered = 0usize;

    let repositories = repository::table
        .select((
            repository::id,
            repository::canonical_git_dir,
            repository::display_name,
            repository::last_opened_at,
            repository::pinned_rank,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i64, Option<i32>)>(&mut connection)
        .expect("repository projection");
    assert!(repositories.is_empty());
    covered += 1;

    let worktrees = worktree::table
        .select((
            worktree::id,
            worktree::repository_id,
            worktree::last_known_path,
            worktree::last_seen_at,
            worktree::presence,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i64, String)>(&mut connection)
        .expect("worktree projection");
    assert!(worktrees.is_empty());
    covered += 1;

    let accounts = provider_account::table
        .select((
            provider_account::id,
            provider_account::provider_kind,
            provider_account::deployment,
            provider_account::host,
            provider_account::remote_account_id,
            provider_account::credential_reference,
            provider_account::login,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, String, Option<String>)>(&mut connection)
        .expect("provider account projection");
    assert!(accounts.is_empty());
    covered += 1;

    let provider_repositories = provider_repository::table
        .select((
            provider_repository::id,
            provider_repository::provider_account_id,
            provider_repository::remote_repository_id,
            provider_repository::display_name,
            provider_repository::full_path,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String)>(&mut connection)
        .expect("provider repository projection");
    assert!(provider_repositories.is_empty());
    covered += 1;

    let pull_requests = pull_request::table
        .select((
            pull_request::id,
            pull_request::provider_repository_id,
            pull_request::remote_pull_request_id,
            pull_request::number,
            pull_request::title,
            pull_request::state,
            pull_request::head_oid,
            pull_request::fetched_at,
            pull_request::base_oid,
            pull_request::author,
            pull_request::labels_json,
            pull_request::review_decision,
            pull_request::provider_updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(
            String,
            String,
            String,
            i32,
            String,
            String,
            String,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<i64>,
        )>(&mut connection)
        .expect("pull request projection");
    assert!(pull_requests.is_empty());
    covered += 1;

    let sync_states =
        pull_request_sync_state::table
            .select((
                pull_request_sync_state::provider_repository_id,
                pull_request_sync_state::generation,
                pull_request_sync_state::revision,
                pull_request_sync_state::status,
                pull_request_sync_state::next_cursor,
                pull_request_sync_state::last_attempt_at,
                pull_request_sync_state::last_page_at,
                pull_request_sync_state::last_complete_at,
                pull_request_sync_state::failure,
            ))
            .limit(ZERO_ROWS)
            .load::<(
                String,
                i64,
                i64,
                String,
                Option<String>,
                i64,
                Option<i64>,
                Option<i64>,
                Option<String>,
            )>(&mut connection)
            .expect("pull request sync state projection");
    assert!(sync_states.is_empty());
    covered += 1;

    let review_drafts = review_draft::table
        .select((
            review_draft::id,
            review_draft::pull_request_id,
            review_draft::local_repository_id,
            review_draft::worktree_id,
            review_draft::base_oid,
            review_draft::head_oid,
            review_draft::state,
            review_draft::verdict,
            review_draft::body,
            review_draft::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            String,
            String,
            String,
            i64,
        )>(&mut connection)
        .expect("review draft projection");
    assert!(review_drafts.is_empty());
    covered += 1;

    let draft_comments = draft_comment::table
        .select((
            draft_comment::id,
            draft_comment::review_draft_id,
            draft_comment::path,
            draft_comment::side,
            draft_comment::line_start,
            draft_comment::line_end,
            draft_comment::context_hash,
            draft_comment::body,
            draft_comment::anchor_head_oid,
            draft_comment::anchor_state,
            draft_comment::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, i32, i32, String, String, String, String, i64)>(
            &mut connection,
        )
        .expect("draft comment projection");
    assert!(draft_comments.is_empty());
    covered += 1;

    let saved_views = saved_pr_view::table
        .select((
            saved_pr_view::id,
            saved_pr_view::name,
            saved_pr_view::validated_filter_json,
            saved_pr_view::sort_order,
            saved_pr_view::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i32, i64)>(&mut connection)
        .expect("saved pr view projection");
    assert!(saved_views.is_empty());
    covered += 1;

    let preset_seeds = saved_pr_view_preset_seed::table
        .select((
            saved_pr_view_preset_seed::provider_account_id,
            saved_pr_view_preset_seed::seeded_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64)>(&mut connection)
        .expect("saved pr view preset seed projection");
    assert!(preset_seeds.is_empty());
    covered += 1;

    let repository_provider_links = repository_provider_link::table
        .select((
            repository_provider_link::id,
            repository_provider_link::local_repository_id,
            repository_provider_link::provider_repository_id,
            repository_provider_link::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i64)>(&mut connection)
        .expect("repository provider link projection");
    assert!(repository_provider_links.is_empty());
    covered += 1;

    let pull_request_reviewers = pull_request_reviewer::table
        .select((
            pull_request_reviewer::pull_request_id,
            pull_request_reviewer::reviewer_kind,
            pull_request_reviewer::reviewer_login,
            pull_request_reviewer::review_state,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String)>(&mut connection)
        .expect("pull request reviewer projection");
    assert!(pull_request_reviewers.is_empty());
    covered += 1;

    let catalogued = user_table_names(&mut connection);
    assert!(!catalogued.is_empty());
    assert_eq!(covered, catalogued.len());
    assert_eq!(covered, SQL_TABLE_NAMES.len());
}

#[test]
fn the_catalog_holds_exactly_the_named_tables() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let mut catalogued = user_table_names(&mut connection);
    catalogued.sort();
    assert!(!catalogued.is_empty());

    let mut declared: Vec<String> =
        SQL_TABLE_NAMES.iter().map(|name| (*name).to_string()).collect();
    declared.sort();

    assert_eq!(catalogued, declared);
}
