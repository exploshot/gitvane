use gitvane_core::issue_intake::{WORK_BRANCH_PREFIX, key_prefix, work_branch_name};

const ISSUE_ID: &str = "NGG-7";
const SLUG_LIMIT: usize = 48;
const FALLBACK_SLUG: &str = "work";
const ADVERSARIAL_TITLES: [&str; 8] =
    ["../x", "a..b", "~^:", "a b\\c", "refs/heads/x", "\u{e9}\u{4e2d}\u{6587}", "", "   "];
const FORBIDDEN_FRAGMENTS: [&str; 7] = ["..", "~", "^", ":", "\\", "//", "@{"];

fn branch(title: &str) -> String {
    work_branch_name(ISSUE_ID, title).unwrap_or_default()
}

#[test]
fn branch_name_follows_the_vue_work_branch_rules() {
    assert_eq!(
        work_branch_name("NGG-2474", "Issue intake: link/create!").ok().as_deref(),
        Some("issue/NGG-2474-issue-intake-link-create")
    );
    let long = branch(&"a".repeat(SLUG_LIMIT * 2));
    assert_eq!(long.len(), format!("{WORK_BRANCH_PREFIX}{ISSUE_ID}-").len() + SLUG_LIMIT);
}

#[test]
fn adversarial_titles_yield_only_safe_branch_names() {
    let names: Vec<String> = ADVERSARIAL_TITLES.iter().map(|title| branch(title)).collect();
    assert_eq!(names.len(), ADVERSARIAL_TITLES.len());
    let head = format!("{WORK_BRANCH_PREFIX}{ISSUE_ID}-");
    for (title, name) in ADVERSARIAL_TITLES.iter().zip(&names) {
        assert!(name.starts_with(&head), "{title:?} gave {name:?}");
        assert!(name.len() > head.len(), "{title:?} gave {name:?}");
        assert!(!name.ends_with('-'), "{title:?} gave {name:?}");
        assert!(
            name.chars().all(|character| character.is_ascii_alphanumeric()
                || character == '-'
                || character == '/'),
            "{title:?} gave {name:?}"
        );
        for fragment in FORBIDDEN_FRAGMENTS {
            assert!(!name.contains(fragment), "{title:?} gave {name:?}");
        }
    }
    let fallbacks = names.iter().filter(|name| name.ends_with(FALLBACK_SLUG)).count();
    assert!(fallbacks >= 3, "empty, blank and non-ASCII titles fall back to the default slug");
}

#[test]
fn issue_ids_that_are_not_tracker_keys_are_refused() {
    let refused = ["ngg-7", "NGG-0", "NGG-07", "7", "NGG-", "-7", "NGG-7x", "../x-1", "N GG-7", ""];
    let refusals = refused.iter().filter(|id| work_branch_name(id, "x").is_err()).count();
    assert_eq!(refusals, refused.len());
}

#[test]
fn key_prefixes_are_trimmed_uppercased_and_validated() {
    let accepted = [(" ngg ", "NGG"), ("NGG", "NGG"), ("a1_b", "A1_B"), ("x", "X")];
    for (input, expected) in accepted {
        assert_eq!(key_prefix(input).ok().as_deref(), Some(expected), "{input:?}");
    }
    let rejected = ["", "   ", "1ngg", "_ngg", "ng-g", "ng g", "ng.g", "\u{e9}a", "ngg/..", "a\nb"];
    let refusals = rejected.iter().filter(|input| key_prefix(input).is_err()).count();
    assert_eq!(refusals, rejected.len());
}

#[cfg(unix)]
const ISSUE_CACHE_FILE: &str = "issue-cache.redb";

#[cfg(unix)]
fn open_with_cache(directory: &std::path::Path) -> store::SqlStore {
    let db = store::open_app_sql_store(directory).unwrap();
    let cache = store::open_or_create(&directory.join(ISSUE_CACHE_FILE)).unwrap();
    db.attach_issue_cache(std::sync::Arc::new(cache)).unwrap();
    db
}

#[tokio::test]
async fn offline_listing_restores_pages_marks_and_only_matching_jira_details() {
    use gitvane_core::issue_intake::{IssueCursor, IssueIntake, IssueScope};
    use shared_types::{
        RepositoryTrackerBinding, TrackerConnection, TrackerIssueListOutcome, TrackerSource,
    };
    use std::sync::Arc;
    use store::issue_cache::{self, CacheKey};

    let root = tempfile::tempdir().unwrap();
    let repository = tempfile::tempdir().unwrap();
    let path = repository.path().to_str().unwrap();
    let jira = TrackerConnection {
        connection_id: "work".into(),
        label: "Work".into(),
        base_url: "https://work.atlassian.net/".into(),
        source: TrackerSource::Jira,
    };
    let bindings = vec![RepositoryTrackerBinding {
        repository_path: path.into(),
        connection_id: jira.connection_id.clone(),
        prefixes: vec!["NGG".into()],
    }];
    let issue = |key: &str| {
        providers::jira::parse_issue_preview(
            &jira,
            key,
            &serde_json::json!({
                "key":key,
                "fields":{
                    "project":{"key":"NGG","name":"Project"},
                    "summary":"Available offline",
                    "updated":"2026-10-13T09:30:00.000+0200",
                    "status":{"name":"Open","statusCategory":{"key":"new"}}
                }
            }),
        )
        .unwrap()
    };
    let mut first = issue(ISSUE_ID);
    let mut second = issue("NGG-8");
    let observed = first.updated_at_millis;
    {
        let db = Arc::new(open_with_cache(root.path()));
        store::put_tracker_connection(&db, &jira).unwrap();
        let version = store::tracker_preview_version(&db, &jira.connection_id).unwrap().unwrap();
        let mut stale_detail = second.clone();
        stale_detail.updated_at_millis = Some(1);
        store::jira_triage::sync_window(
            db.clone(),
            jira.clone(),
            "project = NGG".into(),
            vec![first.clone(), stale_detail, issue("NGG-9")],
            version,
            store::jira_triage::IssueWindow::default(),
        )
        .await
        .unwrap();
        first.details = None;
        second.details = None;
        let size = providers::issue_tracker::ISSUE_PAGE_SIZE as u32;
        for (offset, issues, next_offset) in
            [(0, vec![first.clone()], Some(size)), (size, vec![first, second], Some(size * 2))]
        {
            let key = CacheKey::Tracker {
                connection: jira.clone(),
                repository: path.into(),
                prefix: "NGG".into(),
                assigned: false,
                offset,
                version,
            };
            let page = TrackerIssueListOutcome::Fresh {
                records: issues
                    .iter()
                    .map(|row| providers::issue_sources::tracker(&jira, row).unwrap())
                    .collect(),
                issues,
                next_offset,
                lookup_failures: Vec::new(),
                fetched_at_millis: 1,
            };
            issue_cache::save(&db, &key, &page).await.unwrap();
        }
        let intake = IssueIntake::new(db.clone());
        intake
            .mark_issue(path, None, jira.connection_id.clone(), ISSUE_ID.into(), observed)
            .await
            .unwrap();
        db.close().await.unwrap();
    }
    let db = Arc::new(open_with_cache(root.path()));
    let intake = IssueIntake::new(db);
    let cursor = IssueCursor::new();
    let listing = intake
        .cached_list(path, IssueScope::Open, &cursor, bindings.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(listing.stale);
    assert_eq!(
        listing.issues.iter().map(|row| row.issue_id.as_str()).collect::<Vec<_>>(),
        [ISSUE_ID, "NGG-8"]
    );
    assert!(listing.issues[0].details.is_some());
    assert!(listing.issues[1].details.is_none());
    assert_eq!(
        listing.cursor[&(jira.connection_id.clone(), "NGG".into())],
        2 * providers::issue_tracker::ISSUE_PAGE_SIZE as u32
    );
    assert!(
        intake.cached_list(path, IssueScope::Assigned, &cursor, bindings).await.unwrap().is_none()
    );
    let marks = intake.issue_marks(path, None).await.unwrap();
    assert_eq!(marks[&(jira.connection_id.clone(), ISSUE_ID.into())], observed.unwrap());
    intake.mark_issue(path, None, jira.connection_id.clone(), ISSUE_ID.into(), None).await.unwrap();
    assert!(intake.issue_marks(path, None).await.unwrap().is_empty());
}
