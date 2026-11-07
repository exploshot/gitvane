import unittest
from pathlib import Path

import yaml


WORKFLOWS = Path(__file__).resolve().parents[3] / '.github' / 'workflows'
EXPECTED_WORKFLOWS = 3
EXPECTED_JOBS = 6
EXPECTED_DAGGER_INSTALLS = 4
EXPECTED_REGISTRY_PROXY_STEPS = 7
TAILNET_SCRIPT = 'python3 tools/ci/tailnet_ci.py'
TAILNET_ACTION = 'tailscale/github-action@064b10558093f38325e838ddea35486bdc6b1d5c'
FALLBACK_CONDITION = "steps.tailnet_join.outcome == 'failure'"
HTTP_PROXY = "${{ steps.tailnet_join.outcome == 'failure' && 'http://127.0.0.1:1055' || '' }}"
ENGINE_GROUPS = {
    'tcp://192.0.2.147:1234': 'ngg-remote-dagger-engine',
    'tcp://internal-host.example:1234': 'ngg-macbook-dagger-engine',
}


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

    def test_every_self_hosted_job_joins_tailnet_before_network_work(self):
        hostnames = []
        for path, name, job in self.jobs():
            with self.subTest(path=path, job=name):
                self.assertEqual(job['runs-on'], ['arc-next-git-gui'])
                joins = [(index, step) for index, step in enumerate(job['steps'])
                         if step.get('name') == 'Join tailnet']
                self.assertEqual(len(joins), 1)
                index, join = joins[0]
                self.assertEqual(index, 1)
                self.assertEqual(join['id'], 'tailnet_join')
                self.assertEqual(join['uses'], TAILNET_ACTION)
                self.assertIs(join['continue-on-error'], True)
                self.assertEqual(join['with']['oauth-client-id'],
                                 '${{ secrets.TS_OAUTH_CLIENT_ID }}')
                self.assertEqual(join['with']['oauth-secret'],
                                 '${{ secrets.TS_OAUTH_SECRET }}')
                self.assertEqual(join['with']['tags'], 'tag:ci')
                self.assertEqual(join['with']['version'], '1.102.2')
                self.assertEqual(join['with']['args'], '--accept-dns=true')
                hostname = join['with']['hostname']
                self.assertIn('${{ github.run_id }}', hostname)
                self.assertIn('${{ github.run_attempt }}', hostname)
                if 'matrix' in job.get('strategy', {}):
                    self.assertIn('${{ strategy.job-index }}', hostname)
                hostnames.append(hostname)
                fallback = job['steps'][index + 1]
                self.assertEqual(fallback['name'], 'Join tailnet without sudo')
                self.assertEqual(fallback['if'], FALLBACK_CONDITION)
                self.assertEqual(fallback['env']['TS_OAUTH_SECRET'],
                                 '${{ secrets.TS_OAUTH_SECRET }}')
                self.assertTrue(fallback['run'].startswith(f'{TAILNET_SCRIPT} start --hostname '))
                self.assertIn(f'{hostname}-fallback', fallback['run'])
                leaves = [step for step in job['steps'] if step.get('name') == 'Leave tailnet']
                self.assertEqual(len(leaves), 1)
                self.assertEqual(job['steps'][-1], leaves[0])
                self.assertEqual(leaves[0]['run'], f'{TAILNET_SCRIPT} stop')
                self.assertEqual(leaves[0]['if'], f'always() && {FALLBACK_CONDITION}')
        self.assertEqual(len(hostnames), EXPECTED_JOBS)
        self.assertEqual(len(set(hostnames)), len(hostnames))

    def test_engine_addresses_use_direct_route_or_userspace_bridge(self):
        verify = self.workflows['verify.yml']['jobs']['verify']
        verify_join = verify['steps'][2]
        self.assertIn('--engine "tcp://internal-host.example:1234"',
                      verify_join['run'])
        self.assertEqual(verify['env']['_EXPERIMENTAL_DAGGER_RUNNER_HOST'],
                         'tcp://internal-host.example:1234')
        guest = self.workflows['guest-image.yml']['jobs']['guest-image']
        linux = self.workflows['desktop-bundles.yml']['jobs']['linux']
        macos = self.workflows['desktop-bundles.yml']['jobs']['macos']
        for job in (guest, linux, macos):
            self.assertIn('--engine "$TAILNET_ENGINE"', job['steps'][2]['run'])
        self.assertEqual(guest['env']['TAILNET_ENGINE'], '${{ matrix.engine }}')
        self.assertEqual(guest['env']['_EXPERIMENTAL_DAGGER_RUNNER_HOST'],
                         '${{ matrix.engine }}')
        self.assertEqual(linux['env']['TAILNET_ENGINE'], '${{ matrix.engine }}')
        self.assertEqual(linux['env']['_EXPERIMENTAL_DAGGER_RUNNER_HOST'],
                         '${{ matrix.engine }}')
        self.assertEqual(macos['env']['TAILNET_ENGINE'],
                         'tcp://internal-host.example:1234')
        self.assertEqual(macos['env']['_EXPERIMENTAL_DAGGER_RUNNER_HOST'],
                         macos['env']['TAILNET_ENGINE'])

    def test_registry_steps_use_proxy_when_action_fails(self):
        names = {
            'guest-image.yml': ('Push guest image to tailnet registry',
                                'Pull and verify guest images by digest'),
            'desktop-bundles.yml': ('Store bundle in tailnet registry',
                                    'Store GPUI binary in tailnet registry',
                                    'Fetch pinned macOS SDK',
                                    'Fetch bundles from tailnet registry'),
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

    def test_ci_and_guest_use_clean_cache_slot(self):
        verify = self.workflows['verify.yml']['jobs']['verify']
        gate = next(step for step in verify['steps']
                    if step.get('name') == 'Run verification gate')
        self.assertIn('call --cache-slot=b verify', gate['run'])
        guest = self.workflows['guest-image.yml']['jobs']['guest-image']
        build = next(step for step in guest['steps']
                     if step.get('name') == 'Build native guest image')
        self.assertEqual(build['run'].count('call --cache-slot=b --progress plain'), 2)

    def test_guest_image_shares_engine_concurrency_groups(self):
        guest = self.workflows['guest-image.yml']['jobs']['guest-image']
        self.assertEqual(guest['strategy']['max-parallel'], 1)
        self.assertEqual(guest['concurrency'], {
            'group': '${{ matrix.engine_group }}', 'cancel-in-progress': False,
        })
        entries = guest['strategy']['matrix']['include']
        self.assertEqual(len(entries), len(ENGINE_GROUPS))
        self.assertGreater(len(entries), 0)
        self.assertEqual({entry['engine']: entry['engine_group'] for entry in entries},
                         ENGINE_GROUPS)
        verify = self.workflows['verify.yml']['jobs']['verify']
        engine = verify['env']['_EXPERIMENTAL_DAGGER_RUNNER_HOST']
        self.assertEqual(verify['concurrency']['group'],
                         ENGINE_GROUPS[engine])


if __name__ == '__main__':
    unittest.main()
