use engine_shared::layout_commits;
use shared_types::{CommitNode, GraphLayoutEdge, Signature};

const TS_CASES: [&str; 5] = ["empty", "linear", "fork_merge", "missing_parent", "truncated_tips"];

fn node(sha: &str, parents: &[&str]) -> CommitNode {
    let signature = Signature {
        name: "Author".to_owned(),
        email: "author@example.com".to_owned(),
        timestamp: 0,
        offset_minutes: 0,
    };
    CommitNode {
        sha: sha.to_owned(),
        parents: parents.iter().map(|parent| (*parent).to_owned()).collect(),
        author: signature.clone(),
        committer: signature,
        summary: sha.to_owned(),
        body: None,
    }
}

#[test]
fn the_ported_typescript_cases_preserve_lanes_and_edges() {
    let cases = [
        ("empty", vec![], vec![]),
        ("linear", vec![node("c3", &["c2"]), node("c2", &["c1"]), node("c1", &[])], vec![0, 0, 0]),
        (
            "fork_merge",
            vec![
                node("M", &["A", "B"]),
                node("A", &["Root"]),
                node("B", &["Root"]),
                node("Root", &[]),
            ],
            vec![0, 0, 1, 0],
        ),
        ("missing_parent", vec![node("tip", &["missing-ancestor"])], vec![0]),
        (
            "truncated_tips",
            (0..500)
                .map(|index| node(&format!("tip-{index}"), &[&format!("missing-ancestor-{index}")]))
                .collect(),
            vec![0; 500],
        ),
    ];
    assert!(cases.iter().filter(|(_, commits, _)| !commits.is_empty()).count() >= 4);
    assert_eq!(cases.len(), TS_CASES.len());
    for ((name, commits, lanes), original) in cases.iter().zip(TS_CASES) {
        assert_eq!(*name, original);
        let layout = layout_commits(commits, None);
        assert_eq!(layout.len(), commits.len(), "{name}");
        assert_eq!(layout.iter().map(|row| row.lane).collect::<Vec<_>>(), *lanes, "{name}");
        if *name == "fork_merge" {
            assert_eq!(
                layout[0].edges,
                vec![
                    GraphLayoutEdge { parent_sha: "A".into(), parent_lane: 0, parent_row: 1 },
                    GraphLayoutEdge { parent_sha: "B".into(), parent_lane: 1, parent_row: 2 },
                ]
            );
            let root_edge =
                GraphLayoutEdge { parent_sha: "Root".into(), parent_lane: 0, parent_row: 3 };
            assert_eq!(layout[1].edges, vec![root_edge.clone()]);
            assert_eq!(layout[2].edges, vec![root_edge]);
        }
        if *name == "missing_parent" || *name == "truncated_tips" {
            assert!(layout.iter().all(|row| row.edges.is_empty()));
        }
    }
}

#[test]
fn pinned_sha_claims_lane_zero_when_it_is_in_the_window() {
    let commits = [node("side", &[]), node("pinned", &[])];
    let rows = layout_commits(&commits, Some("pinned"));
    assert_eq!(rows.len(), commits.len());
    assert_eq!(rows.iter().map(|row| row.lane).collect::<Vec<_>>(), [1, 0]);
    assert_eq!(layout_commits(&commits, Some("outside"))[0].lane, 0);
}
