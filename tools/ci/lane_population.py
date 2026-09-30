#!/usr/bin/env python3
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

SNAPSHOT = 'tools/ci/cargo_test_targets.py'
HEADERS = 'headers'
GATED = 'gated'
LIB_SELECTOR = '--lib'
NAMED_SELECTORS = ('--test', '--bin', '--bench', '--example')
AMBIGUOUS_SELECTORS = ('--tests', '--bins', '--benches', '--examples', '--all-targets')
HARNESS_HEADER = re.compile(r'^\s*Running (.+)$')
POPULATION_HEADER = re.compile(r'^running (\d+) tests?$', re.MULTILINE)
DECLARED_TEST = re.compile(r'^\s*#\[(?:[a-z_][\w:]*::)?test(?:\([^)]*\))?\]\s*$', re.MULTILINE)
COMPILER_ARTIFACT = 'compiler-artifact'
DISCOVERED_TEST = re.compile(r'^([^\s].*): test$', re.MULTILINE)
DISCOVERED_SUMMARY = re.compile(r'^(\d+) tests?, (\d+) benchmarks?$', re.MULTILINE)
CONSOLIDATED_TESTS = {
    'git-engine': ('git_engine_integration', 1852),
    'gitvane-core': ('issue_tracker_origin', 15),
    'store': ('store_integration', 604),
    'ngg': ('ngg_integration', 393),
    'providers': ('providers_integration', 611),
    'shared-types': ('shared_types_integration', 287),
    'workspace-runtime': ('workspace_runtime_integration', 294),
    'gitvane-cli': ('gitvane_cli_integration', 545),
}
RESTORED_COMMIT_ROW_TESTS = (
    'arbitrary_commit_worktree_is_detached_and_creates_no_branch',
    'checkout_arbitrary_commit_detaches_head_without_moving_branch',
    'checkout_branch_runs_post_checkout_hook_with_attached_head',
    'checkout_commit_ignores_a_branch_named_like_the_oid',
    'checkout_commit_reports_failed_hook_after_updating_head',
    'checkout_commit_runs_configured_post_checkout_hook_after_detaching_head',
    'dirty_checkout_refuses_without_changing_head_or_bytes',
    'empty_commit_does_not_export_a_header_only_patch',
    'failed_partial_worktree_add_removes_filter_created_content',
    'failed_worktree_checkout_removes_directory_registration_and_branch',
    'failed_worktree_rollback_preserves_original_and_cleanup_errors',
    'generated_commit_patch_contains_a_real_diff',
    'preexisting_worktree_admin_directory_is_preserved',
    'preexisting_worktree_target_is_preserved',
)
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 307)
EXPECTED_NAME_DIGESTS = {
    'git-engine': '2c30ae10d4b4a9d764db920ff785f2c24fffae89b37858c715676c1011bbef0b',
    'gitvane-core': 'b6f139b04f9f44e09b10ba01423bbe810c9934217b8be047e7ac47de9e0cfb80',
    'store': '910c2331e48a3216e2fa32157f4c5b4b81214dd1a23fea74f82866103e8c7a0d',
    'ngg': 'af4582ebf29c8617dbbea553f82cc6ca7e0cafdb8f889cdb7541a1bf6bf6e139',
    'providers': '3842fde2000f2ed1e03d061cc02632ad56504dd65679889353089b6c78d7417c',
    'shared-types': '8801a7c7f04ae6cf502dfc3697e0067d9b02e385671adf2d31652b5843416094',
    'workspace-runtime': '8591965f5130cea179140250434f4710188bf18c4ab749b40e167eff630c8c58',
    'workspace-runtime+lease-test-support': '67c58fa6ea658bf9a68d8e4a302e2fe97f991369d8348caf7a919a4ab651b46c',
    'gitvane-cli': '0d76de8fc95c5072d74ec8b4447e950016eabac73510c55c37dcd3efbfad54b2',
}
GIT_ENGINE_REMOVED_GRAPH_TESTS = (
    'additional_root_does_not_change_a_merge_parents_first_match',
    'ambiguous_filtered_parents_reuse_shared_unmatched_ancestry',
    'ambiguous_matching_chain_worker',
    'ambiguous_merge_page_worker',
    'ambiguous_root_cutoffs_do_not_restart_ancestry_walks',
    'ambiguous_roots_exclude_the_shared_matching_chain',
    'ambiguous_roots_exclude_the_shared_unmatched_chain',
    'ambiguous_unmatched_chain_worker',
    'bounded_filtered_graph_page_worker',
    'converged_filtered_parents_reuse_shared_ancestry',
    'delayed_graph_parent_worker',
    'disjoint_root_does_not_choose_another_merges_filtered_parent',
    'distant_ambiguous_merge_parent_uses_its_own_topological_order',
    'distant_filtered_parents_span_more_than_ten_thousand_commits',
    'distant_merge_parent_matches_stock_git_beyond_the_first_batch',
    'distant_shared_match_batch_does_not_restart_root_walks',
    'filtered_graph_parent_batch_has_no_per_parent_revwalk',
    'filtered_graph_parent_scan_has_a_time_budget',
    'filtered_graph_parent_scan_stops_near_page_boundary',
    'filtered_merge_parent_lookup_reads_only_matching_prefix',
    'filtered_merge_parent_lookup_stops_at_last_early_match',
    'first_page_parent_does_not_scan_a_resolved_unrelated_branch',
    'graph_parent_walk_defaults_to_five_seconds',
    'last_early_filtered_merge_parent_worker',
    'lazy_filtered_merge_parent_worker',
    'linear_graph_parent_batch_uses_the_bounded_stream',
    'matching_descendant_from_another_root_preserves_filtered_parent',
    'matching_root_still_delays_another_merges_filtered_parent',
    'merge_heavy_parent_batch_does_not_query_each_candidate_ancestry',
    'merge_waits_for_both_branches_before_selecting_a_shared_match',
    'nested_ambiguous_roots_exclude_the_shared_unmatched_chain',
    'nested_ambiguous_unmatched_chain_worker',
    'shared_ancestry_visit_set_is_bounded_by_records',
    'shared_independent_branches_do_not_rescan_unreachable_records',
    'shared_match_merge_page_uses_bounded_git_queries',
    'shared_match_respects_git_replacement_topology',
    'shared_matching_parent_keeps_first_parent_priority',
    'shared_matching_parent_uses_stock_topology_with_newer_second_parent',
    'shared_merge_ancestry_is_resolved_once_for_many_roots',
    'shared_merge_ancestry_is_resolved_with_unique_parent_first',
    'shared_merge_ancestry_stays_within_record_visit_budget',
    'shared_merge_ancestry_with_distinct_matches_and_pending_sides_matches_stock_git',
    'shared_merge_entries_bound_actual_ancestry_visits',
    'shared_merge_roots_stay_within_the_runtime_visit_budget',
    'shared_merge_visit_counter_includes_repeated_root_visits',
    'shared_parent_order_is_independent_of_another_roots_descendant',
    'shared_parent_waits_for_independent_branch_with_newer_match',
    'unrelated_merge_candidates_do_not_repeat_ancestry_walks',
)
GIT_ENGINE_ADDED_GRAPH_TEST = 'filtered_graph_without_matching_direct_parents_draws_no_edges'
GIT_ENGINE_RENAMED_GRAPH_TESTS = {
    'hidden_ref_and_author_graph_page_batches_parent_queries': 'hidden_ref_and_author_graph_page_batches_ancestry_queries',
    'merge_parent_author_graph_page_batches_parent_queries': 'merge_parent_author_graph_page_batches_ancestry_queries',
}

FILTERED_TESTS = {
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 1851),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 603),
}
REQUIRED_TEST_NAMES = {
    'git-engine': (
        'repository_discovery::git_dir_discovery_does_not_pollute_the_shared_test_process',
        'branches_batch::independent_pairs_stop_at_their_own_shared_history',
        'diff_renames::selected_workdir_rename_retains_edited_hunk_without_listing_first',
    ),
}


def selected_unit_names(arguments):
    names = []
    index = 0
    while index < len(arguments):
        argument = arguments[index]
        if argument == '--':
            break
        if argument in AMBIGUOUS_SELECTORS:
            raise ValueError(f'{argument} selects an unpredictable number of test binaries')
        if argument == LIB_SELECTOR:
            names.append(argument)
        elif argument in NAMED_SELECTORS:
            index += 1
            if index == len(arguments) or arguments[index].startswith('-'):
                raise ValueError(f'{argument} requires a value')
            names.append(f'{argument} {arguments[index]}')
        index += 1
    if not names:
        raise ValueError('lane population requires an explicit test binary selection')
    return names


def selected_units(arguments):
    return len(selected_unit_names(arguments))


def cargo(arguments, launcher=None):
    command = [sys.executable, SNAPSHOT, 'test', *arguments]
    process = (launcher or subprocess.Popen)(
        command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    collected = []
    for line in process.stdout:
        sys.stdout.write(line)
        sys.stdout.flush()
        collected.append(line)
    process.stdout.close()
    status = process.wait()
    if status != 0:
        raise ValueError(f'cargo test exited {status}')
    return ''.join(collected)


def headers(arguments, launcher=None):
    names = selected_unit_names(arguments)
    reported = []
    harness_name = None
    for line in cargo(arguments, launcher).splitlines():
        header = HARNESS_HEADER.fullmatch(line)
        if header:
            harness_name = header.group(1)
        population = POPULATION_HEADER.fullmatch(line)
        if population:
            label = harness_name if harness_name is not None else f'harness #{len(reported) + 1} (target header unavailable)'
            reported.append((label, int(population.group(1))))
            harness_name = None
    counts = [count for _, count in reported]
    if len(counts) != len(names):
        raise ValueError(
            f'{len(counts)} test binaries reported a population, {len(names)} were selected'
        )
    empty = [name for name, count in reported if count == 0]
    if empty:
        raise ValueError(f'selected test binaries reported an empty population: {", ".join(empty)}')
    print(f'lane population: {sum(counts)} tests across {len(names)} selected binaries')


def clippy_compiler_artifact_paths(arguments, launcher=None):
    command = [sys.executable, SNAPSHOT, 'clippy', *arguments]
    process = (launcher or subprocess.Popen)(
        command, stdout=subprocess.PIPE, stderr=None, text=True,
    )
    paths = []
    for line in process.stdout:
        line = line.strip()
        if not line:
            continue
        message = json.loads(line)
        if message.get('reason') == COMPILER_ARTIFACT:
            paths.append(message['target']['src_path'])
    process.stdout.close()
    status = process.wait()
    if status != 0:
        raise ValueError(f'cargo clippy exited {status}')
    return paths


def gated(source, arguments, launcher=None):
    declared = len(DECLARED_TEST.findall(Path(source).read_text()))
    if declared == 0:
        raise ValueError(f'{source} declares no test attributes for this lane to compile')
    target = Path(source).as_posix()
    compiled = [path for path in clippy_compiler_artifact_paths(arguments, launcher) if path.endswith(target)]
    if not compiled:
        raise ValueError(
            f'{source} declares {declared} tests but no clippy compiler-artifact named it: the target never compiled'
        )
    print(f'lane population: {declared} declared tests compiled from {source} ({compiled[0]})')


def assert_restored_commit_row_tests(names):
    restored = {name.rsplit('::', 1)[-1] for name in names if name.startswith('commit_row_actions::')}
    expected = set(RESTORED_COMMIT_ROW_TESTS)
    if restored != expected:
        missing = sorted(expected - restored)
        extra = sorted(restored - expected)
        raise ValueError(f'git-engine: commit row tests differ from approved inventory: missing {missing}, extra {extra}')


def assert_discovered(package, target, expected, features=None, skip=None, launcher=None):
    arguments = ['--locked', '-p', package]
    if features is not None:
        arguments.extend(['--features', features])
    arguments.extend(['--test', target, '--', '--list'])
    if skip is not None:
        arguments.extend(['--skip', skip])
    output = cargo(arguments, launcher)
    names = DISCOVERED_TEST.findall(output)
    summaries = DISCOVERED_SUMMARY.findall(output)
    if len(summaries) != 1 or len(names) != expected or int(summaries[0][0]) != expected:
        raise ValueError(
            f'{package}: expected {expected} discovered tests, '
            f'found {len(names)} names and {summaries} summaries'
        )
    if len(set(names)) != expected:
        raise ValueError(f'{package}: discovered test names are not unique')
    missing = set(REQUIRED_TEST_NAMES.get(package, ())) - set(names)
    if missing:
        raise ValueError(f'{package}: required tests absent: {", ".join(sorted(missing))}')
    if package == 'git-engine':
        assert_restored_commit_row_tests(names)
    if skip is None:
        identity = package if features is None else f'{package}+{features}'
        expected_digest = EXPECTED_NAME_DIGESTS.get(identity)
        if expected_digest is None:
            raise ValueError(f'{identity}: no approved test inventory')
        baseline_names = [name for name in names if package != 'git-engine' or not name.startswith('commit_row_actions::')]
        if package == 'git-engine':
            added = f'graph_pages::{GIT_ENGINE_ADDED_GRAPH_TEST}'
            if baseline_names.count(added) != 1:
                raise ValueError('git-engine: added graph contract test is missing or repeated')
            baseline_names.remove(added)
            for current, previous in GIT_ENGINE_RENAMED_GRAPH_TESTS.items():
                current = f'graph_pages::{current}'
                if baseline_names.count(current) != 1:
                    raise ValueError(f'git-engine: renamed graph test {current} is missing or repeated')
                baseline_names.remove(current)
                baseline_names.append(f'graph_pages::{previous}')
            removed = {f'graph_pages::{name}' for name in GIT_ENGINE_REMOVED_GRAPH_TESTS}
            if removed & set(baseline_names):
                raise ValueError('git-engine: removed graph tests are still present')
            baseline_names.extend(removed)
        basenames = [name.rsplit('::', 1)[-1] for name in baseline_names]
        actual_digest = hashlib.sha256('\n'.join(sorted(basenames)).encode()).hexdigest()
        if actual_digest != expected_digest:
            raise ValueError(
                f'{identity}: discovered test names differ from approved inventory; '
                f'expected digest {expected_digest}, actual digest {actual_digest}, '
                f'discovered count {len(names)}'
            )
    print(f'lane population: {package} discovered {expected} tests')


def consolidated(launcher=None):
    for package, (target, expected) in CONSOLIDATED_TESTS.items():
        assert_discovered(package, target, expected, launcher=launcher)
        if package in FILTERED_TESTS:
            skip, filtered_expected = FILTERED_TESTS[package]
            assert_discovered(package, target, filtered_expected, skip=skip, launcher=launcher)
    package, target, features, expected = FEATURE_TESTS
    assert_discovered(package, target, expected, features=features, launcher=launcher)


def main(argv, launcher=None):
    if not argv:
        raise ValueError('lane population requires a mode')
    mode, rest = argv[0], argv[1:]
    if mode == HEADERS:
        headers(rest, launcher)
    elif mode == GATED:
        if not rest:
            raise ValueError('gated mode requires the cfg-gated source path')
        gated(rest[0], rest[1:], launcher)
    elif mode == 'consolidated':
        if rest:
            raise ValueError('consolidated mode takes no arguments')
        consolidated(launcher)
    else:
        raise ValueError(f'unknown lane population mode: {mode}')


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except (OSError, ValueError) as error:
        print(f'lane population: {error}', file=sys.stderr)
        sys.exit(1)
