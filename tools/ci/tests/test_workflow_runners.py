import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tomllib
import unittest

import yaml


ROOT = Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / '.github/workflows'


RUNNER_GUARD = ROOT / 'tools/ci/runner_job_guard.sh'
TRIGGERS = True
LATER_STEP = 'later step ran'
WORKER = 'import subprocess, sys; subprocess.run([sys.argv[1]]); print(sys.argv[2])'
PR_CHECKS_WORKFLOW = 'pr-checks.yml'
OUTSIDE_MINUTES = 90
MANUAL_WORKFLOWS = {'guest-image.yml'}
LANDING_WORKFLOWS = {'desktop-bundles.yml', 'verify.yml'} | MANUAL_WORKFLOWS


class WorkflowRunnerTests(unittest.TestCase):
    def test_only_main_and_release_tags_start_a_job_and_secrets_need_an_environment(self):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        self.assertEqual({path.name for path in paths}, LANDING_WORKFLOWS | {PR_CHECKS_WORKFLOW})
        jobs = []
        for path in paths:
            if path.name == PR_CHECKS_WORKFLOW:
                continue
            workflow = yaml.safe_load(path.read_text())
            triggers = workflow[TRIGGERS]
            self.assertLessEqual(set(triggers), {'push', 'workflow_dispatch'}, path.name)
            if path.name in MANUAL_WORKFLOWS:
                self.assertEqual(set(triggers), {'workflow_dispatch'}, path.name)
            else:
                self.assertIn((triggers['push'].get('branches'), triggers['push'].get('tags')),
                              [(['main'], None), (None, ['v*'])], path.name)
            self.assertNotIn('secrets.', str(workflow.get('env')), path.name)
            jobs += [(path.name, name, job) for name, job in workflow['jobs'].items()]
        self.assertEqual(len(jobs), 13)
        self.assertEqual([name for _, name, job in jobs if job['runs-on'] != ['arc-gitvane']], [])
        self.assertEqual([name for _, name, job in jobs if 'secrets.' in str(job) and 'environment' not in job], [])

    def test_only_a_wanted_run_on_main_writes_the_public_guest_package(self):
        workflow = yaml.safe_load((WORKFLOWS / 'guest-image.yml').read_text())
        self.assertIs(workflow[TRIGGERS]['workflow_dispatch']['inputs']['publish']['default'], False)
        self.assertEqual(workflow['permissions'], {'contents': 'read'})
        jobs = workflow['jobs']
        writers = [name for name, job in jobs.items() if 'write' in job.get('permissions', {}).values()]
        self.assertEqual(writers, ['publish'])
        publish = jobs['publish']
        self.assertEqual(publish['if'], "inputs.publish && github.ref == 'refs/heads/main'")
        self.assertIs(publish['steps'][0]['with']['persist-credentials'], False)
        package = re.search(r'"([a-z0-9-]+)"',
                            (ROOT / 'crates/shared-types/src/guest_package.rs').read_text()).group(1)
        self.assertEqual(publish['env']['PUBLIC_PACKAGE'], package)
        self.assertNotIn('dagger', str(publish).lower())

    def test_pr_checks_runs_secret_free_on_a_github_hosted_runner(self):
        workflow = yaml.safe_load((WORKFLOWS / PR_CHECKS_WORKFLOW).read_text())
        self.assertEqual(workflow[TRIGGERS], {'pull_request': None})
        self.assertEqual(workflow['permissions'], {'contents': 'read'})
        self.assertNotIn('environment', str(workflow))
        self.assertNotIn('secrets', str(workflow))
        self.assertTrue(workflow['concurrency']['cancel-in-progress'])
        jobs = list(workflow['jobs'].values())
        self.assertEqual(len(jobs), 1)
        job = jobs[0]
        self.assertEqual(job['runs-on'], 'ubuntu-latest')
        self.assertEqual(job['if'], 'github.event.pull_request.head.repo.full_name != github.repository')
        self.assertNotIn('permissions', job)
        self.assertIs(job['steps'][0]['with']['persist-credentials'], False)
        self.assertEqual(job['timeout-minutes'], OUTSIDE_MINUTES)
        entries = job['strategy']['matrix']['include']
        self.assertLessEqual(len(entries), 8)
        self.assertIn(f'--tests=false --outside-minutes={OUTSIDE_MINUTES} --cargo-jobs=2 ', job['steps'][-1]['run'])
        groups = [entry['lanes'].split(',') for entry in entries]
        lanes = [lane for entry, group in zip(entries, groups) if 'packages' not in entry for lane in group]
        self.assertEqual(len(lanes), len(set(lanes)))
        self.assertEqual([entry['lanes'] for entry in entries if 'packages' in entry],
                         ['rust'] * sum('packages' in entry for entry in entries))
        source = (ROOT / 'ci/src/verify-lane-names.ts').read_text()
        inventory = re.search(r'VERIFY_LANE_NAMES = \[(.*?)\] as const', source, re.DOTALL).group(1)
        known = set(re.findall(r"'(\w+)'", inventory))
        self.assertGreaterEqual(len(known), 6)
        self.assertTrue(set(lanes) <= known)
        self.assertNotIn('muslDaemonTests', lanes)
        constants = re.search(r'const \[(.*?)\] = VERIFY_LANE_NAMES', source).group(1).split(', ')
        names = dict(zip(constants, re.findall(r"'(\w+)'", inventory), strict=True))
        members = re.search(r'CARGO_LANE_NAMES = .*?\(\[(.*?)\]\)', source, re.DOTALL).group(1)
        cargo = {names[constant] for constant in constants if constant in re.findall(r'\w+', members)}
        self.assertGreaterEqual(len(cargo), 4)
        self.assertEqual([group for group in groups if cargo.isdisjoint(group)], [])

    def test_every_workspace_package_is_checked_by_exactly_one_outside_job(self):
        members = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['members']
        packages = [tomllib.loads((ROOT / member / 'Cargo.toml').read_text())['package']['name']
                    for member in members]
        self.assertGreaterEqual(len(packages), 20)
        workflow = yaml.safe_load((WORKFLOWS / PR_CHECKS_WORKFLOW).read_text())
        checked = [name for entry in workflow['jobs']['check']['strategy']['matrix']['include']
                   for name in entry.get('packages', '').split()]
        self.assertEqual(sorted(checked), sorted(packages))

    def test_release_parts_are_placed_on_the_engine_that_builds_them_natively(self):
        jobs = yaml.safe_load((WORKFLOWS / 'desktop-bundles.yml').read_text())['jobs']
        parts = {name: jobs[name] for name in ('bundle', 'linux-app', 'daemons-x86')}
        placed = {}
        for name, job in parts.items():
            self.assertNotIn('max-parallel', job['strategy'])
            self.assertEqual(job['env']['DAGGER_PLATFORM'], '${{ matrix.platform }}')
            entries = job['strategy']['matrix']['include']
            built = {part: entry['platform'] for entry in entries for part in entry['parts'].split()}
            self.assertEqual(set(built), set(job['outputs']), name)
            self.assertFalse(set(built) & set(placed), name)
            placed.update(built)
        self.assertEqual(placed, {'macos-app': 'linux/amd64', 'linux-app': 'linux/amd64',
                                  'macos-daemons-x86_64': 'linux/amd64',
                                  'macos-daemons-aarch64': 'linux/arm64', 'linux-cli': 'linux/arm64',
                                  'lore-helper-linux': 'linux/amd64', 'lore-helper-macos': 'linux/amd64'})
        self.assertEqual([parts[name].get('needs') for name in parts], [None, None, ['linux-app']])
        for joined in ('macos', 'linux'):
            self.assertEqual(jobs[joined]['needs'], list(parts))

    def test_only_the_outside_checks_ask_for_the_longer_time(self):
        callers = [ROOT / 'Makefile', ROOT / 'tools/ci/gate.py', *sorted(WORKFLOWS.glob('*.yml'))]
        self.assertGreaterEqual(len(callers), 6)
        self.assertEqual([path.name for path in callers
                          if re.search(r'outside-?minutes', path.read_text(), re.IGNORECASE)],
                         [PR_CHECKS_WORKFLOW])

    def test_a_job_that_may_write_never_checks_out_the_commit_under_test(self):
        jobs = yaml.safe_load((WORKFLOWS / 'verify.yml').read_text())['jobs']
        writers = [job for job in jobs.values() if 'write' in job.get('permissions', {}).values()]
        self.assertEqual(len(writers), 2)
        self.assertEqual([step for job in writers for step in job['steps'] if 'ref' in step.get('with', {})], [])
        self.assertEqual(jobs['verify-shard']['needs'], ['approved-commit'])
        self.assertEqual(jobs['verify-shard']['steps'][0]['with']['ref'], '${{ env.COMMIT }}')

    def test_the_runner_guard_ends_the_process_that_would_run_the_next_step(self):
        cases = [('push', 'refs/heads/main', True), ('workflow_dispatch', 'refs/heads/main', True),
                 ('push', 'refs/tags/v1.0.0', True), ('push', 'refs/heads/verify/topic', False),
                 ('workflow_dispatch', 'refs/heads/topic', False), ('pull_request', 'refs/pull/1/merge', False),
                 ('pull_request_target', 'refs/heads/main', False), ('issue_comment', 'refs/heads/main', False),
                 ('', '', False)]
        for event, ref, accepted in cases:
            result = subprocess.run([sys.executable, '-c', WORKER, str(RUNNER_GUARD), LATER_STEP],
                                    env={**os.environ, 'GITHUB_EVENT_NAME': event, 'GITHUB_REF': ref},
                                    capture_output=True, text=True, check=False)
            self.assertEqual(LATER_STEP in result.stdout, accepted, (event, ref))
            self.assertEqual(result.returncode, 0 if accepted else -signal.SIGKILL, (event, ref))

    def test_verify_shards_partition_the_full_lane_inventory(self):
        workflow = yaml.safe_load((WORKFLOWS / 'verify.yml').read_text())
        strategy = workflow['jobs']['verify-shard']['strategy']
        self.assertNotIn('max-parallel', strategy)
        shards = strategy['matrix']['include']
        self.assertEqual(len(shards), 2)
        self.assertEqual(len({shard['shard'] for shard in shards}), len(shards))
        names = [lane for shard in shards for lane in shard['lanes'].split(',')]
        source = (ROOT / 'ci/src/verify-lane-names.ts').read_text()
        inventory = re.search(r'VERIFY_LANE_NAMES = \[(.*?)\] as const', source, re.DOTALL).group(1)
        expected = re.findall(r"'(\w+)'", inventory)
        self.assertGreaterEqual(len(expected), 6)
        self.assertEqual(sorted(names), sorted(expected))

    def test_required_check_aggregates_every_shard(self):
        workflow = yaml.safe_load((WORKFLOWS / 'verify.yml').read_text())
        gate = workflow['jobs']['verify']
        self.assertEqual(gate['name'], 'Dagger verification')
        self.assertEqual(gate['needs'], ['verify-shard'])
        self.assertEqual(gate['if'], '${{ always() }}')
        self.assertEqual(gate['steps'][0]['env']['SHARD_RESULT'], '${{ needs.verify-shard.result }}')
        self.assertIn('= success', gate['steps'][0]['run'])


if __name__ == '__main__':
    unittest.main()
