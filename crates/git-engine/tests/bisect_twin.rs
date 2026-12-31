use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use git_engine::{BisectRangeQuery, GitEnvironmentPolicy, WorktreePlacement};
use git2::{Oid, Repository, Signature, Time};
use shared_types::bisect::{BisectPhase, BisectRequest, BisectVerdict};
use test_support::{ScratchRepo, init_repo};

const ENV: GitEnvironmentPolicy = GitEnvironmentPolicy::HonourCaller;
const CHILD: &str = "GITVANE_BISECT_TWIN_CHILD";
const SEED: u64 = 0x4248_b15e_c720_2612;
const GRAPHS: usize = 40;
const GRAPH_WORKERS: usize = 4;
const COMMITS: usize = 18;
const MAX_STEPS: usize = 64;
const TIMESTAMP: i64 = 1_700_000_000;
const NAME: &str = "Bisect fixture";
const EMAIL: &str = "bisect@example.test";

fn child(test: &str) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("bisect_twin::{test}"), "--nocapture"])
        .env(CHILD, "1")
        .env("GIT_AUTHOR_NAME", NAME)
        .env("GIT_AUTHOR_EMAIL", EMAIL)
        .env("GIT_COMMITTER_NAME", NAME)
        .env("GIT_COMMITTER_EMAIL", EMAIL)
        .env("GIT_AUTHOR_DATE", format!("@{TIMESTAMP} +0000"))
        .env("GIT_COMMITTER_DATE", format!("@{TIMESTAMP} +0000"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_GRAFT_FILE")
        .env_remove("GIT_NAMESPACE")
        .env_remove("GIT_PREFIX")
        .env_remove("GIT_CEILING_DIRECTORIES")
        .env_remove("GIT_SHALLOW_FILE")
        .env_remove("GIT_REFLOG_ACTION")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "seed={SEED:x}\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

fn git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    let terminal = args.first() == Some(&"bisect")
        && args.get(1).is_some_and(|action| {
            matches!(*action, "good" | "bad" | "skip" | "next" | "broken" | "working")
        });
    assert!(
        output.status.success() || (terminal && matches!(output.status.code(), Some(2 | 3))),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn random(seed: &mut u64) -> usize {
    *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    (*seed >> 32) as usize
}

fn commit(repo: &Repository, parents: &[Oid], index: usize) -> Oid {
    let parents: Vec<_> = parents.iter().map(|oid| repo.find_commit(*oid).unwrap()).collect();
    let old = parents.first().map(|commit| commit.tree().unwrap());
    let mut builder = repo.treebuilder(old.as_ref()).unwrap();
    let blob = repo.blob(index.to_string().as_bytes()).unwrap();
    let path = if index.is_multiple_of(2) { "tracked.txt" } else { "other.txt" };
    builder.insert(path, blob, 0o100644).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let time = TIMESTAMP + index as i64;
    let signature = Signature::new(NAME, EMAIL, &Time::new(time, 0)).unwrap();
    repo.commit(
        None,
        &signature,
        &signature,
        &format!("commit {index}"),
        &tree,
        &parents.iter().collect::<Vec<_>>(),
    )
    .unwrap()
}

fn history(repo: &Repository, mut seed: u64, linear: bool) -> Vec<Oid> {
    let mut commits = vec![commit(repo, &[], 0)];
    let mut tips = BTreeSet::from([commits[0]]);
    for index in 1..COMMITS {
        let parent = if linear { index - 1 } else { random(&mut seed) % index };
        let mut parents = vec![commits[parent]];
        if !linear && index > 2 && random(&mut seed).is_multiple_of(3) {
            let other = commits[random(&mut seed) % index];
            if other != parents[0] {
                parents.push(other);
            }
        }
        let oid = commit(repo, &parents, index);
        for parent in parents {
            tips.remove(&parent);
        }
        tips.insert(oid);
        commits.push(oid);
    }
    if tips.len() > 1 {
        commits.push(commit(repo, &tips.into_iter().collect::<Vec<_>>(), COMMITS));
    }
    let tip = *commits.last().unwrap();
    repo.reference("refs/heads/main", tip, true, "fixture").unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", NAME).unwrap();
    config.set_str("user.email", EMAIL).unwrap();
    config.set_i64("gc.auto", 0).unwrap();
    config.set_str("core.hooksPath", "/dev/null").unwrap();
    commits
}

struct Pair {
    ours: ScratchRepo,
    stock: ScratchRepo,
    ours_path: PathBuf,
    stock_path: PathBuf,
    commits: Vec<Oid>,
    head_logs: (usize, usize),
}

impl Pair {
    fn restart(&self, arguments: &[&str]) {
        for path in [&self.ours_path, &self.stock_path] {
            git(path, &["bisect", "reset"]);
            let mut args = vec!["bisect", "start"];
            args.extend(arguments);
            git(path, &args);
        }
        self.assert_same();
    }

    fn reset_foreign(&self) {
        let ours = Repository::open(&self.ours_path).unwrap();
        let stock = Repository::open(&self.stock_path).unwrap();
        let before = stock.references_glob("refs/bisect/*").unwrap().count();
        assert!(before > 0);
        let before_files = std::fs::read_dir(stock.path())
            .unwrap()
            .map(Result::unwrap)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("BISECT_"))
            .count();
        assert!(before_files > 0);
        let marker = ours.path().join("gitvane-bisect");
        let bytes = std::fs::read(&marker).unwrap();
        std::fs::remove_file(&marker).unwrap();
        let options = git_engine::BisectStopOptions {
            force: false,
            confirm_without_backup: false,
            confirmed_unsaved_paths: None,
        };
        let mut staged = None;
        assert_eq!(
            git_engine::stop_bisect(
                self.ours.path(),
                self.ours_path.to_str().unwrap(),
                options,
                &mut staged,
                ENV
            )
            .unwrap(),
            None
        );
        assert!(staged.is_none());
        git(&self.stock_path, &["bisect", "reset"]);
        std::fs::write(marker, bytes).unwrap();
        for repo in [&ours, &stock] {
            assert_eq!(repo.references_glob("refs/bisect/*").unwrap().count(), 0);
            let files: Vec<_> = std::fs::read_dir(repo.path())
                .unwrap()
                .map(Result::unwrap)
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("BISECT_"))
                .collect();
            assert!(files.is_empty());
        }
        assert_eq!(ours.head().unwrap().target(), stock.head().unwrap().target());
        let ours_log = std::fs::read(ours.path().join("logs/HEAD")).unwrap();
        let stock_log = std::fs::read(stock.path().join("logs/HEAD")).unwrap();
        assert_eq!(&ours_log[self.head_logs.0..], &stock_log[self.head_logs.1..]);
    }

    fn new(seed: u64, first_parent: bool, paths: Vec<String>) -> Self {
        let ours = init_repo("bisect-twin-ours");
        let stock = init_repo("bisect-twin-stock");
        let linear = !paths.is_empty();
        let commits = history(&ours.repo, seed, linear);
        assert_eq!(commits, history(&stock.repo, seed, linear));
        let bad = commits.last().unwrap().to_string();
        let good = commits[0].to_string();
        let request = BisectRequest { bad: bad.clone(), good: good.clone(), first_parent, paths };
        let preview = git_engine::preview_bisect(ours.path(), &request, ENV).unwrap();
        let stock_path = stock.path.with_extension("bisect");
        git_engine::add_detached_worktree(
            stock.path(),
            "oracle",
            stock_path.to_str().unwrap(),
            &preview.first_commit,
            WorktreePlacement::OutsideRepository,
            ENV,
        )
        .unwrap();
        let stock_repo = Repository::open(&stock_path).unwrap();
        let stock_log = std::fs::read(stock_repo.path().join("logs/HEAD")).unwrap().len();
        let state = git_engine::start_bisect(ours.path(), &request, ENV).unwrap();
        let ours_path = PathBuf::from(state.worktree_path);
        let ours_repo = Repository::open(&ours_path).unwrap();
        let ours_log = std::fs::read(ours_repo.path().join("logs/HEAD")).unwrap().len();
        let mut args = vec!["bisect", "start"];
        if first_parent {
            args.push("--first-parent");
        }
        args.extend([bad.as_str(), good.as_str()]);
        if !request.paths.is_empty() {
            args.push("--");
            args.extend(request.paths.iter().map(String::as_str));
        }
        git(&stock_path, &args);
        let pair =
            Self { ours, stock, ours_path, stock_path, commits, head_logs: (ours_log, stock_log) };
        pair.assert_same();
        pair
    }

    fn assert_same(&self) {
        self.assert_same_state();
        let ours = Repository::open(&self.ours_path).unwrap();
        let stock = Repository::open(&self.stock_path).unwrap();
        assert!(ours.references_glob("refs/bisect/*").unwrap().count() > 0);
        let ours_log = std::fs::read(ours.path().join("logs/HEAD")).unwrap();
        let stock_log = std::fs::read(stock.path().join("logs/HEAD")).unwrap();
        assert_eq!(&ours_log[self.head_logs.0..], &stock_log[self.head_logs.1..]);
    }

    fn assert_same_state(&self) {
        let ours = Repository::open(&self.ours_path).unwrap();
        let stock = Repository::open(&self.stock_path).unwrap();
        let files = |repo: &Repository| {
            let mut files = BTreeMap::new();
            for entry in std::fs::read_dir(repo.path()).unwrap() {
                let entry = entry.unwrap();
                if entry.file_name().to_string_lossy().starts_with("BISECT_") {
                    let text = std::fs::read_to_string(entry.path()).unwrap();
                    let kept: String = text
                        .split_inclusive('\n')
                        .filter(|line| !line.starts_with("# status: "))
                        .collect();
                    files.insert(
                        entry.file_name(),
                        (kept, entry.metadata().unwrap().permissions().mode()),
                    );
                }
            }
            assert!(!files.is_empty());
            files
        };
        assert_eq!(files(&ours), files(&stock), "seed={SEED:x}");
        let refs = |repo: &Repository| {
            repo.references_glob("refs/bisect/*")
                .unwrap()
                .map(|reference| {
                    let reference = reference.unwrap();
                    (reference.name().unwrap().to_owned(), reference.target().unwrap())
                })
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(refs(&ours), refs(&stock));
        assert_eq!(ours.head().unwrap().name(), stock.head().unwrap().name());
        assert_eq!(ours.head().unwrap().target(), stock.head().unwrap().target());
        let entries = |repo: &Repository| {
            repo.index()
                .unwrap()
                .iter()
                .map(|entry| (entry.path, entry.id, entry.mode, entry.flags, entry.flags_extended))
                .collect::<Vec<_>>()
        };
        assert_eq!(entries(&ours), entries(&stock));
        for path in ["tracked.txt", "other.txt"] {
            assert_eq!(
                std::fs::read(self.ours_path.join(path)).ok(),
                std::fs::read(self.stock_path.join(path)).ok()
            );
        }
    }

    fn take_back(&self) {
        let stock = Repository::open(&self.stock_path).unwrap();
        let log = std::fs::read_to_string(stock.path().join("BISECT_LOG")).unwrap();
        let mut lines: Vec<_> =
            log.split_inclusive('\n').filter(|line| !line.starts_with("# status: ")).collect();
        assert!(lines.pop().unwrap().starts_with("git bisect "));
        assert!(lines.pop().unwrap().starts_with("# "));
        let replay = self.stock.path.with_extension("replay");
        std::fs::write(&replay, lines.concat()).unwrap();
        git(&self.stock_path, &["bisect", "replay", replay.to_str().unwrap()]);
        std::fs::remove_file(replay).unwrap();
        let ours = Repository::open(&self.ours_path).unwrap();
        let current = ours.head().unwrap().target().unwrap().to_string();
        git_engine::step_bisect(
            self.ours.path(),
            self.ours_path.to_str().unwrap(),
            &current,
            BisectVerdict::TakeBack,
            ENV,
        )
        .unwrap();
        self.assert_same_state();
    }

    fn advance(&self, verdict: BisectVerdict, stock_on_ours: bool) -> BisectPhase {
        let repo = Repository::open(&self.ours_path).unwrap();
        let oid = repo.head().unwrap().target().unwrap().to_string();
        let terms = std::fs::read_to_string(repo.path().join("BISECT_TERMS")).unwrap();
        let terms: Vec<_> = terms.lines().collect();
        assert_eq!(terms.len(), 2);
        let term = match verdict {
            BisectVerdict::Good => terms[1],
            BisectVerdict::Bad => terms[0],
            BisectVerdict::Skip => "skip",
            BisectVerdict::Next | BisectVerdict::TakeBack => "next",
        };
        if stock_on_ours {
            let args =
                if term == "next" { vec!["bisect", term] } else { vec!["bisect", term, &oid] };
            git(&self.ours_path, &args);
        } else {
            git_engine::step_bisect(
                self.ours.path(),
                self.ours_path.to_str().unwrap(),
                &oid,
                verdict,
                ENV,
            )
            .unwrap();
        }
        let args = if term == "next" { vec!["bisect", term] } else { vec!["bisect", term, &oid] };
        git(&self.stock_path, &args);
        self.assert_same();
        git_engine::read_bisect_states(self.ours.path(), ENV, &|| Ok(()))
            .unwrap()
            .into_iter()
            .find(|state| Path::new(&state.worktree_path) == self.ours_path)
            .unwrap()
            .phase
    }

    fn finish(&self, culprit: Oid, skip: bool, swapped: bool) -> Result<(), String> {
        for index in 0..MAX_STEPS {
            let repo = Repository::open(&self.ours_path).unwrap();
            let current = repo.head().unwrap().target().unwrap();
            let verdict = if skip && index < 3 {
                BisectVerdict::Skip
            } else if current == culprit || repo.graph_descendant_of(current, culprit).unwrap() {
                BisectVerdict::Bad
            } else {
                BisectVerdict::Good
            };
            match self.advance(verdict, swapped && index.is_multiple_of(2)) {
                BisectPhase::Found { commit } if commit == culprit.to_string() => return Ok(()),
                BisectPhase::Found { commit } => {
                    return Err(format!("culprit={culprit}: bisect found {commit} instead"));
                }
                BisectPhase::Ambiguous if skip => return Ok(()),
                BisectPhase::Testing => {}
                phase => return Err(format!("culprit={culprit}: unexpected phase {phase:?}")),
            }
        }
        Err(format!("seed={SEED:x} culprit={culprit}: bisect did not finish"))
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let options = git_engine::BisectStopOptions {
            force: true,
            confirm_without_backup: true,
            confirmed_unsaved_paths: None,
        };
        let mut staged = None;
        git_engine::stop_bisect(
            self.ours.path(),
            self.ours_path.to_str().unwrap(),
            options,
            &mut staged,
            ENV,
        )
        .unwrap();
        staged.unwrap().delete().unwrap();
        git(&self.stock_path, &["bisect", "reset"]);
        git(
            &self.stock.path,
            &["worktree", "remove", "--force", self.stock_path.to_str().unwrap()],
        );
    }
}

#[test]
fn taking_back_an_answer_matches_git_bisect_replay() {
    if child("taking_back_an_answer_matches_git_bisect_replay") {
        return;
    }
    let pair = Pair::new(SEED, false, Vec::new());
    pair.advance(BisectVerdict::Good, false);
    pair.take_back();
    let bad = pair.commits.last().unwrap().to_string();
    let good = pair.commits[0].to_string();
    for path in [&pair.ours_path, &pair.stock_path] {
        git(path, &["bisect", "reset"]);
        git(path, &["bisect", "start"]);
        git(path, &["bisect", "bad", &bad]);
        git(path, &["bisect", "good", &good]);
    }
    pair.take_back();
    pair.take_back();
}

fn every_culprit(graph: usize) -> (usize, Vec<String>) {
    let seed = SEED.wrapping_add(graph as u64);
    let probe = Pair::new(seed, false, Vec::new());
    let culprits = probe.commits[1..].to_vec();
    drop(probe);
    let mut failures = Vec::new();
    for &culprit in &culprits {
        let pair = Pair::new(seed, false, Vec::new());
        if let Err(failure) = pair.finish(culprit, false, true) {
            failures.push(format!("graph={graph}: {failure}"));
        }
    }
    (culprits.len(), failures)
}

#[test]
fn every_culprit_in_40_random_graphs() {
    if child("every_culprit_in_40_random_graphs") {
        return;
    }
    eprintln!("seed={SEED:x}");
    let outcomes: Vec<(usize, Vec<String>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..GRAPH_WORKERS)
            .map(|worker| {
                scope.spawn(move || {
                    (worker..GRAPHS).step_by(GRAPH_WORKERS).map(every_culprit).collect::<Vec<_>>()
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap()).collect()
    });
    assert_eq!(outcomes.len(), GRAPHS);
    let population: usize = outcomes.iter().map(|(cases, _)| cases).sum();
    let failures: Vec<String> = outcomes.into_iter().flat_map(|(_, failures)| failures).collect();
    assert!(population >= GRAPHS * (COMMITS - 1));
    assert!(
        failures.is_empty(),
        "{} of {population} cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn first_parent_paths_and_skip_match_git() {
    if child("first_parent_paths_and_skip_match_git") {
        return;
    }
    let mut failures = Vec::new();
    for (first_parent, paths, skip) in [
        (true, Vec::new(), false),
        (false, vec!["tracked.txt".to_owned()], false),
        (false, Vec::new(), true),
    ] {
        let pair = Pair::new(SEED, first_parent, paths);
        let culprit = if first_parent {
            let mut commit = pair.ours.repo.find_commit(*pair.commits.last().unwrap()).unwrap();
            while commit.parent_count() > 0 && commit.parent_id(0).unwrap() != pair.commits[0] {
                commit = commit.parent(0).unwrap();
            }
            commit.id()
        } else {
            pair.commits[10]
        };
        if let Err(failure) = pair.finish(culprit, skip, true) {
            failures.push(format!("first_parent={first_parent} skip={skip}: {failure}"));
        }
    }
    assert!(failures.is_empty(), "{} case(s) failed:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn only_skipped_left_matches_git() {
    if child("only_skipped_left_matches_git") {
        return;
    }
    let pair = Pair::new(SEED, false, Vec::new());
    for _ in 0..MAX_STEPS {
        if matches!(pair.advance(BisectVerdict::Skip, false), BisectPhase::Ambiguous) {
            return;
        }
    }
    panic!("seed={SEED:x}: skipped bisect did not finish");
}

#[test]
fn range_order_and_weights_match_git() {
    if child("range_order_and_weights_match_git") {
        return;
    }
    let pair = Pair::new(SEED, false, Vec::new());
    let bad = pair.commits.last().unwrap().to_string();
    let good = [pair.commits[0].to_string()];
    let query = BisectRangeQuery { bad: &bad, good: &good, first_parent: false, paths: &[] };
    let commits =
        git_engine::possible_bisect_commits(pair.ours.path(), &query, &[], ENV, &|| Ok(()))
            .unwrap();
    let stock = git(&pair.stock.path, &["rev-list", &bad, "--not", &good[0]]);
    assert!(!commits.is_empty());
    assert_eq!(commits, stock.lines().map(str::to_owned).collect::<Vec<_>>());
}

#[test]
fn renamed_terms_and_reset_continue_both_ways() {
    if child("renamed_terms_and_reset_continue_both_ways") {
        return;
    }
    let pair = Pair::new(SEED, false, Vec::new());
    pair.restart(&[
        "--term-bad=broken",
        "--term-good=working",
        &pair.commits.last().unwrap().to_string(),
        &pair.commits[0].to_string(),
    ]);
    pair.finish(pair.commits[10], false, true).unwrap();
    pair.reset_foreign();
}

#[test]
fn merge_base_first_and_bad_match_git() {
    if child("merge_base_first_and_bad_match_git") {
        return;
    }
    let mut failures = Vec::new();
    for bad_base in [false, true] {
        let pair = Pair::new(SEED, false, vec!["tracked.txt".to_owned()]);
        let base = pair.commits[6];
        let good = commit(&pair.ours.repo, &[base], COMMITS + 1);
        assert_eq!(good, commit(&pair.stock.repo, &[base], COMMITS + 1));
        pair.restart(&[&pair.commits.last().unwrap().to_string(), &good.to_string()]);
        let current = Repository::open(&pair.ours_path).unwrap().head().unwrap().target().unwrap();
        assert_eq!(current, base);
        let verdict = if bad_base { BisectVerdict::Bad } else { BisectVerdict::Good };
        let phase = pair.advance(verdict, false);
        if bad_base {
            if !matches!(&phase, BisectPhase::FixedSince { merge_base } if *merge_base == base.to_string())
            {
                failures.push(format!("bad_base={bad_base}: unexpected phase {phase:?}"));
            }
        } else if !matches!(&phase, BisectPhase::Testing) {
            failures.push(format!("bad_base={bad_base}: unexpected phase {phase:?}"));
        } else if let Err(failure) = pair.finish(pair.commits[10], false, true) {
            failures.push(format!("bad_base={bad_base}: {failure}"));
        }
        pair.reset_foreign();
    }
    assert!(failures.is_empty(), "{} case(s) failed:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn pathspec_magic_matches_git() {
    if child("pathspec_magic_matches_git") {
        return;
    }
    let pair = Pair::new(SEED, false, Vec::new());
    let bad = pair.commits.last().unwrap().to_string();
    let good = [pair.commits[0].to_string()];
    let cases = [
        vec!["tracked.txt".to_owned()],
        vec!["*.txt".to_owned()],
        vec![".".to_owned()],
        vec![":(literal)tracked.txt".to_owned()],
        vec![":(glob)**/*.txt".to_owned()],
        vec![":(icase)TRACKED.txt".to_owned()],
        vec![":(exclude)other.txt".to_owned()],
        vec!["*.txt".to_owned(), ":!other.txt".to_owned()],
    ];
    let mut population = 0;
    for paths in cases {
        let query = BisectRangeQuery { bad: &bad, good: &good, first_parent: false, paths: &paths };
        let ours =
            git_engine::possible_bisect_commits(pair.ours.path(), &query, &[], ENV, &|| Ok(()))
                .unwrap();
        let mut args = vec!["rev-list", &bad, "--not", &good[0], "--"];
        args.extend(paths.iter().map(String::as_str));
        let stock = git(&pair.stock.path, &args);
        assert!(!stock.is_empty(), "{paths:?}");
        assert_eq!(ours, stock.lines().map(str::to_owned).collect::<Vec<_>>(), "{paths:?}");
        population += stock.lines().count();
    }
    assert!(population >= pair.commits.len() - 1);
}
