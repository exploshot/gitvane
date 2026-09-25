mod common;

use common::{assert_failure, assert_success, gv_in, json_in, AUTHOR, EMAIL, TRACKED};
use gitvane_cli::{GlobalArgs, Target};
use shared_types::GraphPageRequest;
use std::collections::BTreeSet;
use std::path::Path;
use workspace_runtime::reads::{ReadOperation, ReadResult};

fn append_commit(
    repo: &git2::Repository,
    directory: &Path,
    contents: &str,
    message: &str,
) -> git2::Oid {
    std::fs::write(directory.join(TRACKED), contents).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap()
}

#[test]
fn log_lists_every_commit_with_short_sha_and_summary() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let expected_population = 3;
    let expected_shas: BTreeSet<String> =
        [fixture.head.to_string(), second.to_string(), third.to_string()].into_iter().collect();
    assert_eq!(expected_shas.len(), expected_population);

    let (exit, reply) = json_in(&fixture.path, ["log"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), expected_population);
    assert_eq!(reply["result"]["data"]["hasMore"], false);
    let actual_shas: BTreeSet<String> =
        nodes.iter().map(|node| node["sha"].as_str().unwrap().to_owned()).collect();
    assert_eq!(actual_shas, expected_shas);

    let human = gv_in(&fixture.path, ["log"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert_eq!(text.lines().count(), expected_population);
    assert!(text.contains("third"));
    assert!(text.contains("second"));
    assert!(text.contains("fixture"));
}

#[test]
fn log_decorates_the_head_commit_with_the_current_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let human = gv_in(&fixture.path, ["log"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(&format!("HEAD -> {branch}")), "{text}");
}

#[test]
fn log_decorates_a_tag_pointing_at_a_commit() {
    let fixture = common::repository();
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.tag_lightweight("v1", commit.as_object(), false).unwrap();
    let human = gv_in(&fixture.path, ["log"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("tag: v1"), "{text}");
}

#[test]
fn a_zero_limit_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "0"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn a_non_numeric_limit_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "many"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn a_limit_above_the_page_bound_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let bound = git_engine::GraphPageLimits::default().max_page_nodes;
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", &(bound + 1).to_string()]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn hidden_ref_excludes_reachable_commits_with_or_without_a_positive_ref() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    fixture.repo.reference("refs/heads/old", second, true, "old tip").unwrap();
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let full = format!("refs/heads/{branch}");
    let hidden = "^refs/heads/old";
    for refs in [vec![full.as_str(), hidden], vec![full.as_str(), "refs/heads/old", hidden]] {
        let mut args = vec!["log"];
        args.extend(refs);
        let (exit, reply) = json_in(&fixture.path, args);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0]["sha"], third.to_string());
    }
    let (exit, reply) = json_in(&fixture.path, ["log", hidden]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    let mut walk = fixture.repo.revwalk().unwrap();
    walk.push_head().unwrap();
    assert!(walk.count() > 0);
    assert_eq!(nodes.len(), 0);
    let (exit, reply) = json_in(&fixture.path, ["log", &full, &format!("^{full}")]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 0);
    assert_ne!(third, second);
    assert_ne!(second, fixture.head);
}

#[test]
fn hidden_ref_log_matches_stock_git_for_positive_revisions() {
    let fixture = common::repository();
    let old = append_commit(&fixture.repo, &fixture.path, "two\n", "old");
    fixture.repo.reference("refs/heads/old", old, true, "old tip").unwrap();
    let main = append_commit(&fixture.repo, &fixture.path, "three\n", "main");
    let head = fixture.repo.head().unwrap().name().unwrap().to_owned();
    for refs in [
        vec![head.as_str(), "^refs/heads/old"],
        vec![head.as_str(), "refs/heads/old", "^refs/heads/old"],
    ] {
        let stock = std::process::Command::new("git")
            .arg("-C")
            .arg(&fixture.path)
            .arg("rev-list")
            .args(&refs)
            .output()
            .unwrap();
        assert!(stock.status.success());
        let expected: BTreeSet<String> =
            String::from_utf8(stock.stdout).unwrap().lines().map(str::to_owned).collect();
        assert_eq!(expected.len(), 1);
        assert!(expected.contains(&main.to_string()));
        let mut args = vec!["log"];
        args.extend(refs);
        let (exit, reply) = json_in(&fixture.path, args);
        assert_eq!(exit, stock.status.code().unwrap(), "{reply}");
        assert_success(&reply, "log", "graphPage");
        let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), expected.len());
        let actual: BTreeSet<String> =
            nodes.iter().map(|node| node["sha"].as_str().unwrap().to_owned()).collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn an_empty_hidden_ref_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["log", "^"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn a_solo_positive_ref_filter_limits_the_page_to_its_ancestry() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let full = format!("refs/heads/{branch}");
    let (exit, reply) = json_in(&fixture.path, ["log", &full]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["sha"], fixture.head.to_string());
}

#[test]
fn log_resolves_short_ids_and_parent_expressions() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let short = &fixture.head.to_string()[..8];
    for revision in [short, "HEAD~1"] {
        let (exit, reply) = json_in(&fixture.path, ["log", revision]);
        assert_eq!(exit, 0);
        assert_success(&reply, "log", "graphPage");
        let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), fixture.repo.find_commit(fixture.head).unwrap().parent_count() + 1);
        assert!(!nodes.is_empty());
        assert_eq!(nodes[0]["sha"], fixture.head.to_string());
    }
    assert_ne!(second, fixture.head);
}

#[test]
fn hidden_short_id_and_parent_expression_are_accepted() {
    let fixture = common::repository();
    append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let mut walk = fixture.repo.revwalk().unwrap();
    walk.push_head().unwrap();
    assert!(walk.count() > 0);
    let short = &fixture.head.to_string()[..8];
    for hidden in [format!("^{short}"), "^HEAD~1".to_owned()] {
        let (exit, reply) = json_in(&fixture.path, ["log", &hidden]);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 0);
    }
}

#[tokio::test]
async fn cursor_pagination_produces_disjoint_pages_covering_the_full_history() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let expected_shas: BTreeSet<String> =
        [fixture.head.to_string(), second.to_string(), third.to_string()].into_iter().collect();
    let expected_population = expected_shas.len();
    assert_eq!(expected_population, 3);

    let global = GlobalArgs {
        repo: Some(fixture.path.clone()),
        json: false,
        remote: None,
        grant: None,
        interactive_credentials: false,
        mcp_invocation: false,
    };
    let target = Target::open(&global).await.unwrap();

    let mut seen = BTreeSet::new();
    let mut cursor = None;
    let mut pages = 0u32;
    loop {
        let request = GraphPageRequest {
            pinned_sha: None,
            seed_filter: None,
            cursor: cursor.clone(),
            limit: 1,
        };
        let result = target.read(ReadOperation::GraphPage { request }).await.unwrap();
        let ReadResult::GraphPage(page) = result else {
            unreachable!("expected a graph page result");
        };
        pages += 1;
        for node in &page.nodes {
            assert!(seen.insert(node.sha.clone()), "duplicate sha across pages: {}", node.sha);
        }
        match (page.has_more, page.next_cursor.clone()) {
            (true, Some(next)) => cursor = Some(next),
            _ => break,
        }
    }
    assert_eq!(pages as usize, expected_population, "one page per commit at limit=1");
    assert_eq!(seen, expected_shas);
    target.close().await.unwrap();
}

#[test]
fn printed_cursor_resumes_across_cli_processes() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let expected_shas: BTreeSet<String> =
        [fixture.head.to_string(), second.to_string(), third.to_string()].into_iter().collect();
    assert_eq!(expected_shas.len(), 3);

    let human = gv_in(&fixture.path, ["log", "--limit", "1"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    let cursor = text.lines().find_map(|line| line.strip_prefix("next ")).unwrap();

    let mut seen = BTreeSet::new();
    let mut pages = 0;
    let mut next = Some(cursor.to_owned());
    while let Some(cursor) = next {
        let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "1", "--cursor", &cursor]);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let page = &reply["result"]["data"];
        let nodes = page["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        assert!(seen.insert(nodes[0]["sha"].as_str().unwrap().to_owned()));
        pages += 1;
        next = page["nextCursor"].as_object().map(|value| {
            format!(
                "{}:{}",
                value["snapshotId"].as_str().unwrap(),
                value["position"].as_str().unwrap()
            )
        });
    }
    assert_eq!(pages, 2);
    assert_eq!(seen.len(), 2);
    assert!(seen.is_subset(&expected_shas));
    let first = expected_shas.difference(&seen).collect::<Vec<_>>();
    assert_eq!(first.len(), 1);
    assert!(text.contains(&first[0][..7]));
}

#[test]
fn printed_cursor_resumes_across_cli_processes_with_exclusion() {
    let fixture = common::repository();
    let old = append_commit(&fixture.repo, &fixture.path, "two\n", "old");
    fixture.repo.reference("refs/heads/old", old, true, "old tip").unwrap();
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let fourth = append_commit(&fixture.repo, &fixture.path, "four\n", "fourth");
    let branch = fixture.repo.head().unwrap().name().unwrap().to_owned();
    assert_ne!(third, fourth);

    let first = gv_in(&fixture.path, ["log", "--limit", "1", &branch, "^refs/heads/old"]);
    assert!(first.status.success());
    let text = String::from_utf8(first.stdout).unwrap();
    assert!(text.contains(&fourth.to_string()[..7]));
    let cursor = text.lines().find_map(|line| line.strip_prefix("next ")).unwrap();
    let (exit, reply) = json_in(
        &fixture.path,
        ["log", "--limit", "1", "--cursor", cursor, &branch, "^refs/heads/old"],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "graphPage");
    let page = &reply["result"]["data"];
    let nodes = page["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["sha"], third.to_string());
    assert_eq!(page["hasMore"], false);
}

#[test]
fn printed_cursor_rejects_a_different_exclusion_in_a_new_process() {
    let fixture = common::repository();
    let old = append_commit(&fixture.repo, &fixture.path, "two\n", "old");
    fixture.repo.reference("refs/heads/old", old, true, "old tip").unwrap();
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    append_commit(&fixture.repo, &fixture.path, "four\n", "fourth");
    fixture.repo.reference("refs/heads/third", third, true, "third tip").unwrap();
    let branch = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "1", &branch, "^refs/heads/old"]);
    assert_eq!(exit, 0, "{reply}");
    let value = &reply["result"]["data"]["nextCursor"];
    assert!(value.is_object());
    let cursor = format!(
        "{}:{}",
        value["snapshotId"].as_str().unwrap(),
        value["position"].as_str().unwrap()
    );
    let (exit, reply) = json_in(
        &fixture.path,
        ["log", "--limit", "1", "--cursor", &cursor, &branch, "^refs/heads/third"],
    );
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");
}

#[test]
fn portable_cursor_rejects_tampering_and_changed_history() {
    let fixture = common::repository();
    append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "1"]);
    assert_eq!(exit, 0);
    let value = &reply["result"]["data"]["nextCursor"];
    let cursor = format!(
        "{}:{}",
        value["snapshotId"].as_str().unwrap(),
        value["position"].as_str().unwrap()
    );
    let mut tampered = cursor.clone();
    tampered.pop();
    tampered.push(if cursor.ends_with('0') { '1' } else { '0' });
    let (exit, reply) = json_in(&fixture.path, ["log", "--cursor", &tampered]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");

    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let (exit, reply) = json_in(&fixture.path, ["log", "--cursor", &cursor, &branch]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");

    let other = common::repository();
    append_commit(&other.repo, &other.path, "two\n", "second");
    let (exit, reply) = json_in(&other.path, ["log", "--cursor", &cursor]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");

    append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let (exit, reply) = json_in(&fixture.path, ["log", "--cursor", &cursor]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");
}
