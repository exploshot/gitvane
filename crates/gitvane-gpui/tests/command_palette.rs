use std::collections::BTreeMap;
use std::path::Path;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    CommandPalette, CommitRanking, FileRanking, HighlightStep, Needle, PaletteEntry,
    PaletteRepository, PaletteScope, PaletteSources, PaletteTarget, RefRowKind, RefRowView,
    palette_entries,
};
use gitvane_gpui::shortcuts::{FETCH_REPOSITORY_ID, Platform, ShortcutRegistry};
use shared_types::{CommitNode, Signature};

const HASH_BRANCH: &str = "fix#42";
const AT_BRANCH: &str = "@scope/at@name";
const SETTINGS_KEY: &str = "action-repository-settings";

fn reference(label: &str) -> RefRowView {
    RefRowView {
        id: format!("refs/heads/{label}"),
        kind: RefRowKind::LocalBranch,
        color: None,
        label: label.to_owned(),
        current: false,
        ahead: 0,
        behind: 0,
        readout: None,
        tooltip: None,
        meta: None,
        overlap_hint: None,
    }
}

fn entries(
    query: &str,
    repository: Option<PaletteRepository>,
    uses: &BTreeMap<String, u32>,
) -> Vec<PaletteEntry> {
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    let refs = [reference(HASH_BRANCH), reference(AT_BRANCH)];
    palette_entries(
        &PaletteSources {
            registry: &registry,
            repositories: &[],
            refs: &refs,
            refs_repository: None,
            pull_requests: &[],
            files: &[],
            commits: &[],
            uses,
            repository,
        },
        query,
    )
}

fn labels(found: &[PaletteEntry]) -> Vec<&str> {
    found.iter().map(|entry| entry.label.as_str()).collect()
}

fn node(sha: &str, summary: &str) -> CommitNode {
    let signature = Signature {
        name: "Ada".to_owned(),
        email: "ada@example.test".to_owned(),
        timestamp: 0,
        offset_minutes: 0,
    };
    CommitNode {
        sha: sha.to_owned(),
        parents: Vec::new(),
        author: signature.clone(),
        committer: signature,
        summary: summary.to_owned(),
        body: None,
    }
}

#[test]
fn a_leading_character_narrows_the_search() {
    let cases = [
        ("@main", PaletteScope::Refs),
        ("#main", PaletteScope::Commits),
        ("/main", PaletteScope::Files),
        ("!main", PaletteScope::PullRequests),
        (">main", PaletteScope::Commands),
        ("main", PaletteScope::All),
    ];
    for (query, scope) in cases {
        assert_eq!(PaletteScope::split(query), (scope, "main"));
    }
}

#[test]
fn branches_with_prefix_characters_in_their_name_are_found() {
    let uses = BTreeMap::new();
    for (query, label) in
        [(HASH_BRANCH, HASH_BRANCH), ("@fix#4", HASH_BRANCH), ("@@scope/at@", AT_BRANCH)]
    {
        assert_eq!(labels(&entries(query, None, &uses)), [label], "{query}");
    }
}

#[test]
fn the_most_used_command_comes_first() {
    let uses = BTreeMap::from([(SETTINGS_KEY.to_owned(), 3)]);
    let found = entries(">", None, &uses);
    assert!(found.len() > 1);
    assert_eq!(found[0].key, SETTINGS_KEY);
}

#[test]
fn a_typing_error_still_matches_and_marks_letters() {
    for typed in ["setings", "settnigs", "settimgs"] {
        let found = Needle::new(typed).find("Open Settings");
        assert!(
            found.is_some_and(|found| found.errors == 1 && !found.ranges.is_empty()),
            "{typed}"
        );
    }
    assert!(Needle::new("zzzzzz").find("Open Settings").is_none());
    assert!(Needle::new("opn").find("Open Settings").is_none());
}

#[test]
fn commands_that_cannot_run_say_why() {
    let uses = BTreeMap::new();
    let reason = |repository| {
        entries(">", repository, &uses)
            .into_iter()
            .find(|entry| entry.target == PaletteTarget::Command(FETCH_REPOSITORY_ID))
            .map(|entry| entry.disabled_reason)
    };
    assert_eq!(reason(None), Some(Some(copy::PALETTE_REASON_NO_REPOSITORY.as_str())));
    let loading = Some(PaletteRepository::Loading);
    assert_eq!(reason(loading), Some(Some(copy::PALETTE_REASON_LOADING.as_str())));
    let local = PaletteRepository::Ready {
        remote: false,
        branch: true,
        offered: Default::default(),
        kind: Default::default(),
    };
    assert_eq!(reason(Some(local)), Some(Some(copy::PALETTE_REASON_NO_REMOTE.as_str())));
    let remote = PaletteRepository::Ready {
        remote: true,
        branch: true,
        offered: Default::default(),
        kind: Default::default(),
    };
    assert_eq!(reason(Some(remote)), Some(None));
}

#[test]
fn answers_for_an_older_input_are_dropped() {
    let mut palette = CommandPalette::default();
    palette.set_query("#old".to_owned());
    let older = palette.generation();
    palette.set_query("#new".to_owned());
    let mut ranking = CommitRanking::new("old");
    ranking.take(&[node(&"a".repeat(40), "old")]);
    let commits = ranking.hits();
    assert!(!palette.apply_commits(older, commits.clone()));
    assert!(palette.commits().is_empty());
    assert!(palette.apply_commits(palette.generation(), commits));
    assert_eq!(palette.commits().len(), 1);
}

#[test]
fn commits_match_message_author_and_id() {
    let nodes = [node(&"1".repeat(40), "Add palette"), node(&"2".repeat(40), "Other")];
    for (term, expected) in
        [("palette", 1), ("ada@", 2), ("2222", 1), ("paltte", 1), ("reason why", 0)]
    {
        let mut ranking = CommitRanking::new(term);
        ranking.take(&nodes);
        assert_eq!(ranking.hits().len(), expected, "{term}");
    }
}

#[test]
fn exact_file_matches_come_before_misspelled_ones() {
    let paths = ["src/palete.rs".to_owned(), "src/palette.rs".to_owned()];
    let mut ranking = FileRanking::new("palette");
    ranking.take(&paths);
    let found: Vec<_> = ranking.hits().into_iter().map(|file| file.label).collect();
    assert_eq!(found, ["src/palette.rs", "src/palete.rs"]);
}

#[test]
fn exact_hits_of_any_kind_come_before_misspelled_ones() {
    let uses = BTreeMap::new();
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    let refs = [reference("setings")];
    let found = palette_entries(
        &PaletteSources {
            registry: &registry,
            repositories: &[],
            refs: &refs,
            refs_repository: None,
            pull_requests: &[],
            files: &[],
            commits: &[],
            uses: &uses,
            repository: None,
        },
        "setings",
    );
    assert_eq!(labels(&found).first(), Some(&"setings"));
    let mut sections: Vec<_> = found.iter().map(|entry| entry.section).collect();
    sections.dedup();
    assert_eq!(
        sections,
        [copy::PALETTE_SECTION_REFS.as_str(), copy::PALETTE_SECTION_SIMILAR.as_str()]
    );
}

#[test]
fn a_held_entry_stays_selected_while_results_arrive() {
    let uses = BTreeMap::new();
    let mut palette = CommandPalette::default();
    palette.set_entries(entries("@", None, &uses), None);
    palette.step(HighlightStep::Next, palette.entries().len());
    let held = palette.active_entry().map(|entry| entry.key.clone());
    let mut reordered = entries("@", None, &uses);
    reordered.reverse();
    palette.set_entries(reordered, None);
    assert_eq!(palette.active_entry().map(|entry| entry.key.clone()), held);
}

#[test]
fn stored_counts_are_merged_not_replaced() {
    let mut palette = CommandPalette::default();
    palette.count_use(SETTINGS_KEY);
    palette.merge_uses(BTreeMap::from([(SETTINGS_KEY.to_owned(), 4), ("other".to_owned(), 2)]));
    palette.merge_uses(BTreeMap::from([(SETTINGS_KEY.to_owned(), 1)]));
    let expected = BTreeMap::from([(SETTINGS_KEY.to_owned(), 4), ("other".to_owned(), 2)]);
    assert_eq!(palette.uses(), &expected);
}

#[test]
fn a_commit_id_matches_anywhere_from_four_characters() {
    let nodes = [node("aaaa1234bbbb", "Change")];
    for (term, expected) in [("1234", 1), ("BBBB", 1), ("123", 0)] {
        let mut ranking = CommitRanking::new(term);
        ranking.take(&nodes);
        assert_eq!(ranking.hits().len(), expected, "{term}");
    }
}

#[test]
fn the_start_list_leads_with_the_most_used_entries() {
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    let refs: Vec<_> = (0..12).map(|number| reference(&format!("topic-{number}"))).collect();
    let counted = format!("/work/one:{}", refs[11].id);
    let uses = BTreeMap::from([(counted.clone(), 3), (SETTINGS_KEY.to_owned(), 1)]);
    let start = |repository: &str| {
        palette_entries(
            &PaletteSources {
                registry: &registry,
                repositories: &[],
                refs: &refs,
                refs_repository: Some(Path::new(repository)),
                pull_requests: &[],
                files: &[],
                commits: &[],
                uses: &uses,
                repository: Some(PaletteRepository::Ready {
                    remote: true,
                    branch: true,
                    offered: Default::default(),
                    kind: Default::default(),
                }),
            },
            "",
        )
    };
    let section = copy::PALETTE_SECTION_MOST_USED.as_str();
    let found = start("/work/one");
    let leading: Vec<_> =
        found.iter().take(uses.len()).map(|entry| (entry.key.as_str(), entry.section)).collect();
    assert_eq!(leading, [(counted.as_str(), section), (SETTINGS_KEY, section)]);
    assert_eq!(found[0].target.use_key(), Some(counted));
    let elsewhere = start("/work/two");
    assert_eq!(elsewhere.first().map(|entry| entry.key.as_str()), Some(SETTINGS_KEY));
}
