use std::collections::HashSet;

fn seed_tips() -> [(&'static str, &'static str); 2] {
    [("HEAD", "c3"), ("refs/remotes/origin/main", "c2")]
}

#[test]
fn cache_key_tracks_every_seed_tip_and_is_stable() {
    let seed_tips = seed_tips();
    let seed_tip_population = seed_tips.len();
    let stable_key = store::commit_graph_cache_key("repo-a", &seed_tips);
    let reordered_key = store::commit_graph_cache_key("repo-a", &[seed_tips[1], seed_tips[0]]);
    assert_eq!(stable_key, reordered_key);

    let mut key_set = HashSet::new();
    assert!(key_set.insert(stable_key));
    for tip_index in 0..seed_tip_population {
        let mut changed_seed_tips = seed_tips;
        changed_seed_tips[tip_index].1 = "changed-target";
        let changed_key = store::commit_graph_cache_key("repo-a", &changed_seed_tips);
        assert!(key_set.insert(changed_key));
    }

    let expected_key_population = seed_tip_population + 1;
    let actual_key_population = key_set.len();
    assert_eq!(actual_key_population, expected_key_population);
}
