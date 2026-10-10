use super::*;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

const SNAPSHOT_ENV: &str = "NGG_RESTACK_SNAPSHOT";
const SNAPSHOT_REVISION: &str = "22cdc5965ee065ece90004cdbbe25c64b5db87f9";
const SNAPSHOT_TREE: &str = "c6955576c1b1efd2ba0364be388dc7cf4dfc53f6";
const PROJECT_FILE: &str = "README.md";
const MOVED_FILE: &str = "README-renamed.md";
const COMPETING_FILE: &str = "README-competing.md";
const EDIT: &str = "\nNGG-406 controlled history edit.\n";
const SAMPLES: usize = 3;
const MINIMUM_PROJECT_FILES: usize = 2_000;
const MINIMUM_PROJECT_BYTES: usize = 20_000_000;

#[derive(Clone, Copy, Debug)]
enum History {
    RenameEdit,
    CompetingRename,
    SyntheticAnchor,
}

#[derive(Clone, Copy, Debug)]
enum Detection {
    Default,
    Enabled,
    Disabled,
}

struct Case {
    scenario: Scenario,
    primitive: [Oid; 3],
    expected: Oid,
    disabled_expected: Option<Oid>,
    branch: &'static str,
}

fn snapshot_tree(repo: &Repository, directory: &Path, population: &mut (usize, usize)) -> Oid {
    let mut builder = repo.treebuilder(None).unwrap();
    let mut entries: Vec<_> = std::fs::read_dir(directory).unwrap().map(Result::unwrap).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        assert_ne!(name, ".git");
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        let (oid, mode) = if metadata.is_dir() {
            (snapshot_tree(repo, &path, population), 0o040000)
        } else {
            let (bytes, mode) = if metadata.file_type().is_symlink() {
                (std::fs::read_link(&path).unwrap().into_os_string().into_encoded_bytes(), 0o120000)
            } else {
                assert!(metadata.is_file());
                let mode =
                    if metadata.permissions().mode() & 0o111 == 0 { FILE_MODE } else { 0o100755 };
                (std::fs::read(&path).unwrap(), mode)
            };
            population.0 += 1;
            population.1 += bytes.len();
            (repo.blob(&bytes).unwrap(), mode)
        };
        builder.insert(Path::new(&name), oid, mode).unwrap();
    }
    builder.write().unwrap()
}

fn seeded_fixture(name: &str, snapshot: &Path) -> BareRemoteFixture {
    let fixture = BareRemoteFixture::new(name);
    let repo = &fixture.local;
    let mut population = (0, 0);
    let tree = snapshot_tree(repo, snapshot, &mut population);
    assert_eq!(tree.to_string(), SNAPSHOT_TREE);
    assert!(population.0 >= MINIMUM_PROJECT_FILES);
    assert!(population.1 >= MINIMUM_PROJECT_BYTES);
    let imported = repo.find_tree(tree).unwrap();
    let mut builder = repo.treebuilder(Some(&imported)).unwrap();
    assert!(builder.get(TRACKED_FILE).unwrap().is_none());
    builder
        .insert(
            TRACKED_FILE,
            repo.blob(common::bare_remote::INITIAL_CONTENT.as_bytes()).unwrap(),
            FILE_MODE,
        )
        .unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    let parent = repo.find_commit(repo.refname_to_id(MAIN_REF).unwrap()).unwrap();
    repo.commit(Some(MAIN_REF), &signature, &signature, "project snapshot", &tree, &[&parent])
        .unwrap();
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
    println!(
        "NGG406_PROJECT revision={SNAPSHOT_REVISION} files={} bytes={} tree={}",
        population.0,
        population.1,
        imported.id()
    );
    drop(builder);
    drop(imported);
    drop(parent);
    drop(tree);
    fixture
}

fn edit_tree(
    repo: &Repository,
    original: Oid,
    remove: Option<&str>,
    name: &str,
    text: &str,
) -> Oid {
    let tree = repo.find_tree(original).unwrap();
    let mut builder = repo.treebuilder(Some(&tree)).unwrap();
    if let Some(remove) = remove {
        builder.remove(remove).unwrap();
    }
    builder.insert(name, repo.blob(text.as_bytes()).unwrap(), FILE_MODE).unwrap();
    builder.write().unwrap()
}

fn commit_tree(repo: &Repository, parent: Oid, tree: Oid) -> Oid {
    let parent = repo.find_commit(parent).unwrap();
    let tree = repo.find_tree(tree).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, "controlled project history", &tree, &[&parent])
        .unwrap()
}

fn simple_case(fixture: BareRemoteFixture, history: History) -> Case {
    let repo = &fixture.local;
    let base = repo.refname_to_id(MAIN_REF).unwrap();
    let base_tree = tree_of(repo, base);
    let text = file_at(repo, base, PROJECT_FILE);
    assert!(!text.is_empty());
    let ours = edit_tree(repo, base_tree, Some(PROJECT_FILE), MOVED_FILE, &text);
    let theirs = match history {
        History::RenameEdit => {
            edit_tree(repo, base_tree, None, PROJECT_FILE, &format!("{text}{EDIT}"))
        }
        History::CompetingRename => {
            edit_tree(repo, base_tree, Some(PROJECT_FILE), COMPETING_FILE, &text)
        }
        History::SyntheticAnchor => unreachable!("separate anchor constructor"),
    };
    let trunk = commit_tree(repo, base, ours);
    let branch = commit_tree(repo, base, theirs);
    repo.reference(MAIN_REF, trunk, true, REF_LOG).unwrap();
    repo.reference(&format!("{REF_PREFIX}{BRANCH_A}"), branch, true, REF_LOG).unwrap();
    let stack = Stack {
        id: StackId::new("representative-rename".to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: BRANCH_A.to_string(),
            tip_oid: branch.to_string(),
            provider_binding: None,
        }],
        edges: vec![StackEdge {
            child_branch: BRANCH_A.to_string(),
            parent_branch: MAIN_BRANCH.to_string(),
            fork_oid: base.to_string(),
            primary: true,
        }],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let ancestry = StackRepository::open(
        repo.workdir().unwrap().to_str().unwrap(),
        STACK_ANCESTRY_MAX_COMMITS,
    )
    .unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    let expected = edit_tree(repo, ours, None, MOVED_FILE, &format!("{text}{EDIT}"));
    let disabled_expected = match history {
        History::CompetingRename => Some(edit_tree(repo, ours, None, COMPETING_FILE, &text)),
        History::RenameEdit => None,
        History::SyntheticAnchor => unreachable!("separate anchor constructor"),
    };
    Case {
        scenario: Scenario {
            fixture,
            validated,
            originals: vec![(BRANCH_A.to_string(), branch)],
            trunk,
            structural_policy: git_engine::StructuralPolicy::Enabled,
        },
        primitive: [base_tree, ours, theirs],
        expected,
        disabled_expected,
        branch: BRANCH_A,
    }
}

fn anchor_case(fixture: BareRemoteFixture) -> Case {
    let mut scenario = anchor_fixture_in(
        fixture,
        AnchorLayers {
            root: ROOT_CONTENT,
            first_edit: PR1_EDIT_CONTENT,
            branch_head: BRANCH_C_EDIT_CONTENT,
            trunk_lead: Some(ANCHOR_LEAD_TRUNK_CONTENT),
            squash: ANCHOR_LEAD_SQUASH_CONTENT,
            trunk_edit: ANCHOR_LEAD_TRUNK_REFINED_CONTENT,
            revert: ANCHOR_LEAD_PR3_CONTENT,
            descendant_edit: ANCHOR_LEAD_PR4_CONTENT,
        },
    );
    let repo = scenario.repo();
    assert!(tier1_direct_merge_conflicts(&scenario));
    let old_pr3 = scenario.original(PR3_BRANCH);
    let text = file_at(repo, old_pr3, PROJECT_FILE);
    let renamed_trunk =
        edit_tree(repo, tree_of(repo, scenario.trunk), Some(PROJECT_FILE), MOVED_FILE, &text);
    let trunk = commit_tree(repo, scenario.trunk, renamed_trunk);
    let picked_tree =
        edit_tree(repo, tree_of(repo, old_pr3), None, PROJECT_FILE, &format!("{text}{EDIT}"));
    let pr3 = commit_tree(repo, old_pr3, picked_tree);
    let pr4 = commit_file(repo, pr3, TRACKED_FILE, ANCHOR_LEAD_PR4_CONTENT, PR4_MESSAGE);
    for (branch, oid) in [(MAIN_BRANCH, trunk), (PR3_BRANCH, pr3), (PR4_BRANCH, pr4)] {
        repo.reference(&format!("{REF_PREFIX}{branch}"), oid, true, REF_LOG).unwrap();
    }
    let mut stack = scenario.validated.stack().clone();
    for node in &mut stack.nodes {
        node.tip_oid = tip(repo, &node.branch_name).to_string();
    }
    stack.edges.iter_mut().find(|edge| edge.child_branch == PR4_BRANCH).unwrap().fork_oid =
        pr3.to_string();
    let ancestry = StackRepository::open(scenario.repo_path(), STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    let before_pick =
        edit_tree(repo, renamed_trunk, None, TRACKED_FILE, ANCHOR_LEAD_PR3_RESULT_CONTENT);
    let expected = edit_tree(repo, before_pick, None, MOVED_FILE, &format!("{text}{EDIT}"));
    let primitive = [tree_of(repo, old_pr3), before_pick, picked_tree];
    scenario.validated = validated;
    scenario.originals = vec![(PR3_BRANCH.to_string(), pr3), (PR4_BRANCH.to_string(), pr4)];
    scenario.trunk = trunk;
    Case { scenario, primitive, expected, disabled_expected: None, branch: PR3_BRANCH }
}

fn primitive(case: &Case, history: History, sample: usize) -> Vec<String> {
    let mut measured = Vec::new();
    let repo = case.scenario.repo();
    let modes = [Detection::Default, Detection::Enabled, Detection::Disabled];
    for offset in 0..modes.len() {
        let mode = modes[(sample + offset) % modes.len()];
        let start = Instant::now();
        let trees = case.primitive.map(|oid| repo.find_tree(oid).unwrap());
        let mut options = git2::MergeOptions::new();
        let options = match mode {
            Detection::Default => None,
            Detection::Enabled => Some(options.find_renames(true)),
            Detection::Disabled => Some(options.find_renames(false)),
        };
        let mut index =
            repo.merge_trees(&trees[0], &trees[1], &trees[2], options.as_deref()).unwrap();
        let elapsed = start.elapsed().as_nanos();
        assert!(index.iter().count() >= MINIMUM_PROJECT_FILES);
        let conflict = index.has_conflicts();
        match (history, mode) {
            (History::CompetingRename, Detection::Default | Detection::Enabled) => {
                assert!(conflict);
                let paths: BTreeSet<_> = index
                    .conflicts()
                    .unwrap()
                    .flat_map(|entry| {
                        let entry = entry.unwrap();
                        [entry.ancestor, entry.our, entry.their]
                            .into_iter()
                            .flatten()
                            .map(|entry| entry.path)
                    })
                    .collect();
                assert_eq!(
                    paths,
                    BTreeSet::from(
                        [PROJECT_FILE, MOVED_FILE, COMPETING_FILE]
                            .map(|path| path.as_bytes().to_vec())
                    )
                );
            }
            (_, Detection::Disabled) => match case.disabled_expected {
                Some(expected) => {
                    assert!(!conflict);
                    assert_eq!(index.write_tree_to(repo).unwrap(), expected);
                }
                None => assert!(conflict),
            },
            _ => {
                assert!(!conflict);
                assert_eq!(index.write_tree_to(repo).unwrap(), case.expected);
            }
        }
        println!(
            "NGG406_REP_PRIMITIVE history={history:?} sample={sample} mode={mode:?} merge_ns={elapsed} conflicts={conflict}"
        );
        measured.push(format!("{mode:?}"));
    }
    measured
}

#[test]
#[ignore = "NGG-406: requires authenticated project snapshot and remote measurement"]
fn measure_project_histories() {
    let snapshot = PathBuf::from(std::env::var(SNAPSHOT_ENV).expect("snapshot directory required"));
    let mut runs = BTreeMap::new();
    let mut primitive_rows = BTreeSet::new();
    for sample in 0..SAMPLES {
        for history in [History::RenameEdit, History::CompetingRename, History::SyntheticAnchor] {
            let fixture =
                seeded_fixture(&format!("representative-{history:?}-{sample}"), &snapshot);
            let case = match history {
                History::SyntheticAnchor => anchor_case(fixture),
                _ => simple_case(fixture, history),
            };
            let scenario = &case.scenario;
            assert!(!scenario.validated.ordered_nodes().is_empty());
            let before_refs: Vec<_> = scenario.originals.clone();
            let start = Instant::now();
            let preview = scenario.preview();
            let preview_ns = start.elapsed().as_nanos();
            assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
            scenario.assert_refs_at_originals();
            let root = scenario.pause_root();
            let mut journal = RecordingJournal::default();
            let start = Instant::now();
            let operation = apply_restack(
                scenario.context(&root),
                &scenario.operation_id(),
                &scenario.validated,
                &preview,
                &(),
                &mut journal,
            )
            .unwrap();
            let apply_ns = start.elapsed().as_nanos();
            let rewritten =
                preview.affected_refs.iter().filter(|entry| entry.proposed_oid.is_some()).count();
            assert_eq!(operation.steps.len(), rewritten);
            match history {
                History::CompetingRename => assert_eq!(rewritten, 0),
                History::RenameEdit | History::SyntheticAnchor => {
                    assert!(rewritten > 0);
                }
            }
            assert_eq!(journal.operation.as_ref(), Some(&operation));
            match history {
                History::RenameEdit => {
                    assert_eq!(operation.state, StackOperationState::Completed);
                    assert_eq!(verdict(&preview, case.branch), StackNodePreviewVerdict::Clean);
                    assert_eq!(
                        tree_of(scenario.repo(), tip(scenario.repo(), case.branch)),
                        case.expected
                    );
                    assert_eq!(
                        parent_of(scenario.repo(), tip(scenario.repo(), case.branch)),
                        scenario.trunk
                    );
                }
                History::CompetingRename => {
                    assert!(matches!(operation.state, StackOperationState::Paused { .. }));
                    assert_eq!(paused_branches(&operation), vec![case.branch]);
                    assert_eq!(
                        verdict(&preview, case.branch),
                        StackNodePreviewVerdict::NeedsResolution
                    );
                    for (branch, oid) in &before_refs {
                        assert_eq!(tip(scenario.repo(), branch), *oid);
                    }
                }
                History::SyntheticAnchor => {
                    assert!(matches!(operation.state, StackOperationState::Paused { .. }));
                    assert_eq!(paused_branches(&operation), vec![PR4_BRANCH]);
                    assert_eq!(
                        verdict(&preview, PR3_BRANCH),
                        StackNodePreviewVerdict::AutoResolved
                    );
                    assert_eq!(
                        tier_of(&operation, PR3_BRANCH),
                        Some(StackResolutionTier::SyntheticAnchor)
                    );
                    assert_eq!(
                        tree_of(scenario.repo(), tip(scenario.repo(), PR3_BRANCH)),
                        case.expected
                    );
                    assert_eq!(tip(scenario.repo(), PR4_BRANCH), scenario.original(PR4_BRANCH));
                }
            }
            println!(
                "NGG406_REP_RUN history={history:?} sample={sample} preview_ns={preview_ns} apply_ns={apply_ns}"
            );
            for mode in primitive(&case, history, sample) {
                assert!(primitive_rows.insert((format!("{history:?}"), sample, mode)));
            }
            assert!(runs.insert((format!("{history:?}"), sample), ()).is_none());
        }
    }
    assert_eq!(runs.len(), 9);
    assert_eq!(primitive_rows.len(), 27);
}
