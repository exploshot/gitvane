import unittest
from pathlib import Path

import yaml


WORKFLOWS = Path(__file__).resolve().parents[3] / '.github' / 'workflows'
EXPECTED_WORKFLOWS = 3
EXPECTED_JOBS = 6
EXPECTED_NETWORK_JOBS = 5
AGGREGATE_JOB = ('verify.yml', 'verify')
AGGREGATE_RUN = 'test "$SHARD_RESULT" = success'
EXPECTED_DAGGER_INSTALLS = 3
EXPECTED_LEASED_STEPS = 3
EXPECTED_REGISTRY_PROXY_STEPS = 2
TAILNET_SCRIPT = 'python3 tools/ci/tailnet_ci.py'
TAILNET_ACTION_NAME = 'tailscale/github-action'
HTTP_PROXY = 'http://127.0.0.1:1055'
ENGINE_GROUPS = {'ngg-remote-dagger-engine', 'ngg-macbook-dagger-engine'}


class CiTailnetRoutingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        cls.workflows = {path.name: yaml.safe_load(path.read_text()) for path in paths}

    def jobs(self):
        self.assertEqual(len(self.workflows), EXPECTED_WORKFLOWS)
        jobs = [(path, name, job) for path, workflow in self.workflows.items()
                for name, job in workflow['jobs'].items()]
        self.assertEqual(len(jobs), EXPECTED_JOBS)
        self.assertGreater(len(jobs), 0)
        return jobs

    def network_jobs(self):
        jobs = self.jobs()
        aggregate = [job for path, name, job in jobs if (path, name) == AGGREGATE_JOB]
        self.assertEqual(len(aggregate), 1)
        self.assertEqual([step.get('run') for step in aggregate[0]['steps']], [AGGREGATE_RUN])
        self.assertEqual(aggregate[0]['runs-on'], ['arc-next-git-gui'])
        network = [entry for entry in jobs if (entry[0], entry[1]) != AGGREGATE_JOB]
        self.assertEqual(len(network), EXPECTED_NETWORK_JOBS)
        return network

    def test_every_self_hosted_job_joins_tailnet_before_network_work(self):
        hostnames = []
        for path, name, job in self.network_jobs():
            with self.subTest(path=path, job=name):
                self.assertEqual(job['runs-on'], ['arc-next-git-gui'])
                joins = [(index, step) for index, step in enumerate(job['steps'])
                         if step.get('name') == 'Join tailnet']
                self.assertEqual(len(joins), 1)
                index, join = joins[0]
                self.assertEqual(index, 1)
                self.assertNotIn('uses', join)
                self.assertNotIn('id', join)
                self.assertNotIn('if', join)
                self.assertNotIn('continue-on-error', join)
                self.assertEqual(join['env']['TS_OAUTH_SECRET'],
                                 '${{ secrets.TS_OAUTH_SECRET }}')
                self.assertTrue(join['run'].startswith(f'{TAILNET_SCRIPT} start --hostname '))
                self.assertIn('${{ github.run_id }}', join['run'])
                self.assertIn('${{ github.run_attempt }}', join['run'])
                if 'matrix' in job.get('strategy', {}):
                    self.assertIn('${{ strategy.job-index }}', join['run'])
                hostnames.append(join['run'])
                leaves = [step for step in job['steps'] if step.get('name') == 'Leave tailnet']
                self.assertEqual(len(leaves), 1)
                self.assertEqual(job['steps'][-1], leaves[0])
                self.assertEqual(leaves[0]['run'], f'{TAILNET_SCRIPT} stop')
                self.assertEqual(leaves[0]['if'], 'always()')
        self.assertEqual(len(hostnames), EXPECTED_NETWORK_JOBS)
        self.assertEqual(len(set(hostnames)), len(hostnames))

    def test_no_workflow_uses_tailscale_action(self):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        self.assertEqual(len(paths), EXPECTED_WORKFLOWS)
        for path in paths:
            text = path.read_text()
            self.assertNotIn(TAILNET_ACTION_NAME, text)
            self.assertNotIn('tailnet_join', text)

    def test_leased_jobs_use_lease_proxy_not_fixed_engine(self):
        for path, name, job in self.network_jobs():
            with self.subTest(path=path, job=name):
                join = job['steps'][1]
                self.assertNotIn('--engine', join['run'])
                self.assertNotIn('TAILNET_ENGINE', job.get('env', {}))

    def test_registry_steps_use_userspace_proxy(self):
        names = {
            'guest-image.yml': ('Push guest image to tailnet registry',
                                'Pull and verify guest images by digest'),
        }
        steps = [(path, name, step) for path, workflow in self.workflows.items()
                 for job in workflow['jobs'].values() for step in job['steps']
                 for name in names.get(path, ()) if step.get('name') == name]
        self.assertEqual(len(steps), EXPECTED_REGISTRY_PROXY_STEPS)
        self.assertGreater(len(steps), 0)
        for path, name, step in steps:
            with self.subTest(path=path, step=name):
                self.assertEqual(step['env']['https_proxy'], HTTP_PROXY)
                self.assertEqual(step['env']['no_proxy'], '')

    def test_dagger_downloads_have_bounded_retries(self):
        installs = [(path, name, step) for path, name, job in self.jobs()
                    for step in job['steps'] if step.get('name') == 'Install Dagger']
        self.assertEqual(len(installs), EXPECTED_DAGGER_INSTALLS)
        for path, name, step in installs:
            with self.subTest(path=path, job=name):
                env = {**self.workflows[path].get('env', {}),
                       **self.workflows[path]['jobs'][name].get('env', {})}
                self.assertEqual(env['DAGGER_DOWNLOAD_RETRIES'], 3)
                self.assertEqual(env['DAGGER_DOWNLOAD_RETRY_DELAY_SECONDS'], 2)
                self.assertEqual(env['DAGGER_DOWNLOAD_TIMEOUT_SECONDS'], 120)
                self.assertIn('--retry "$DAGGER_DOWNLOAD_RETRIES"', step['run'])
                self.assertIn('--retry-delay "$DAGGER_DOWNLOAD_RETRY_DELAY_SECONDS"',
                              step['run'])
                self.assertIn('--retry-all-errors', step['run'])
                self.assertIn('--max-time "$DAGGER_DOWNLOAD_TIMEOUT_SECONDS"',
                              step['run'])

    def test_leased_workflow_calls_use_the_capacity_aware_entry_point(self):
        calls = [(path, step['run']) for path, workflow in self.workflows.items()
                 for job in workflow['jobs'].values() for step in job['steps']
                 if 'dagger-lease --repo' in step.get('run', '')]
        self.assertEqual(len(calls), EXPECTED_LEASED_STEPS)
        for path, script in calls:
            with self.subTest(path=path):
                invocations = [line for line in script.splitlines() if 'dagger --mod ci call' in line]
                self.assertGreater(len(invocations), 0)
                for invocation in invocations:
                    self.assertIn('python3 tools/ci/gate.py dagger-call -- dagger --mod ci call',
                                  invocation)

    def test_ci_and_guest_use_clean_cache_slot(self):
        verify = self.workflows['verify.yml']['jobs']['verify-shard']
        gate = next(step for step in verify['steps']
                    if step.get('name') == 'Run verification gate')
        self.assertIn('python3 tools/ci/gate.py dagger-call -- dagger --mod ci call --cache-slot=b verify',
                      gate['run'])
        guest = self.workflows['guest-image.yml']['jobs']['guest-image']
        build = next(step for step in guest['steps']
                     if step.get('name') == 'Build native guest image')
        self.assertEqual(build['run'].count('call --cache-slot=b --progress plain'), 2)

    def test_guest_image_shares_engine_concurrency_groups(self):
        guest = self.workflows['guest-image.yml']['jobs']['guest-image']
        self.assertEqual(guest['strategy']['max-parallel'], 1)
        self.assertEqual(guest['concurrency'], {
            'group': '${{ matrix.engine_group }}', 'cancel-in-progress': False, 'queue': 'max',
        })
        entries = guest['strategy']['matrix']['include']
        self.assertEqual(len(entries), len(ENGINE_GROUPS))
        self.assertGreater(len(entries), 0)
        self.assertEqual({entry['engine_group'] for entry in entries}, ENGINE_GROUPS)


if __name__ == '__main__':
    unittest.main()
