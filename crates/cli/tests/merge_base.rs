use crate::common;

use common::{AUTHOR, EMAIL, json_in};

const NOT_ANCESTOR_EXIT: i32 = 1;
const NOT_FOUND_EXIT: i32 = 3;
const MISSING_REVISION: &str = "missing-revision";

fn commit_on(
    repo: &git2::Repository,
    reference: &str,
    parent: git2::Oid,
    message: &str,
) -> git2::Oid {
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = repo.find_commit(parent).unwrap();
    repo.commit(
        Some(reference),
        &signature,
        &signature,
        message,
        &parent.tree().unwrap(),
        &[&parent],
    )
    .unwrap()
}

#[test]
fn is_ancestor_exit_codes_follow_the_history() {
    let fixture = common::repository();
    let root = fixture.head.to_string();
    let main = commit_on(&fixture.repo, "HEAD", fixture.head, "main work").to_string();
    let side = commit_on(&fixture.repo, "refs/heads/side", fixture.head, "side work").to_string();
    let cases = [
        (&root, &main, 0),
        (&root, &side, 0),
        (&main, &main, 0),
        (&main, &root, NOT_ANCESTOR_EXIT),
        (&main, &side, NOT_ANCESTOR_EXIT),
        (&side, &main, NOT_ANCESTOR_EXIT),
    ];
    let tips = [&root, &main, &side];
    assert_eq!(tips.iter().collect::<std::collections::HashSet<_>>().len(), 3);
    for tip in [&main, &side] {
        let mut walk = fixture.repo.revwalk().unwrap();
        walk.push(git2::Oid::from_str(tip).unwrap()).unwrap();
        assert_eq!(walk.count(), 2);
    }
    let mut exits_seen = std::collections::BTreeSet::new();
    for (ancestor, descendant, expected) in cases {
        let (exit, reply) =
            json_in(&fixture.path, ["merge-base", "--is-ancestor", ancestor, descendant]);
        assert_eq!(exit, expected, "{ancestor} {descendant}");
        assert_eq!(reply["result"]["data"], expected == 0);
        exits_seen.insert(exit);
    }
    assert_eq!(exits_seen, std::collections::BTreeSet::from([0, NOT_ANCESTOR_EXIT]));
}

#[test]
fn is_ancestor_reports_an_unknown_revision_as_a_typed_error() {
    let fixture = common::repository();
    let head = fixture.head.to_string();
    let pairs = [(MISSING_REVISION, head.as_str()), (head.as_str(), MISSING_REVISION)];
    assert!(!pairs.is_empty());
    for (ancestor, descendant) in pairs {
        let (exit, _) =
            json_in(&fixture.path, ["merge-base", "--is-ancestor", ancestor, descendant]);
        assert_eq!(exit, NOT_FOUND_EXIT);
    }
}
