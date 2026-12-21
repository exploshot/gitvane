import shlex
import unittest
from pathlib import Path

import yaml


ROOT = Path(__file__).resolve().parents[3]
WORKFLOW = ROOT / '.github' / 'workflows' / 'guest-image.yml'
EXPECTED_JOB_COUNT = 2
EXPECTED_ARCHITECTURES = {
    'x86_64-linux': ('ngg-remote-dagger-engine', 'x86_64_pins', 'linux/amd64'),
    'aarch64-linux': ('ngg-macbook-dagger-engine', 'aarch64_pins', 'linux/arm64'),
}


class GuestImageWorkflowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.workflow = yaml.safe_load(WORKFLOW.read_text())

    def test_all_jobs_use_tailnet_runner(self):
        jobs = self.workflow['jobs']
        self.assertEqual(len(jobs), EXPECTED_JOB_COUNT)
        self.assertGreater(len(jobs), 0)
        for job in jobs.values():
            self.assertEqual(job['runs-on'], ['arc-next-git-gui'])

    def test_build_matrix_uses_pinned_amd64_dagger_and_engine_groups(self):
        build = self.workflow['jobs']['guest-image']
        entries = build['strategy']['matrix']['include']
        self.assertEqual(len(entries), len(EXPECTED_ARCHITECTURES))
        self.assertGreater(len(entries), 0)
        actual = {entry['arch']: (entry['engine_group'], entry['output'], entry['platform']) for entry in entries}
        self.assertEqual(actual, EXPECTED_ARCHITECTURES)
        install = next(step for step in build['steps'] if step.get('name') == 'Install Dagger')
        self.assertIn('dagger_v${DAGGER_VERSION}_linux_amd64.tar.gz', install['run'])
        self.assertIn('$DAGGER_SHA256_LINUX_AMD64', install['run'])
        self.assertNotIn('TAILNET_ENGINE', build.get('env', {}))
        self.assertEqual(build['env']['DAGGER_PLATFORM'], '${{ matrix.platform }}')
        self.assertEqual(build['concurrency']['group'], '${{ matrix.engine_group }}')
        make = next(step for step in build['steps'] if step.get('name') == 'Build native guest image')
        self.assertIn('guest-image GUEST_IMAGE_ARCH=', make['run'])

    def test_no_actions_artifact_transfer(self):
        jobs = self.workflow['jobs']
        self.assertEqual(len(jobs), EXPECTED_JOB_COUNT)
        self.assertGreater(len(jobs), 0)
        steps = [step for job in jobs.values() for step in job['steps']]
        self.assertGreater(len(steps), 0)
        for step in steps:
            action = step.get('uses', '')
            self.assertNotIn('actions/upload-artifact', action)
            self.assertNotIn('actions/download-artifact', action)

    def test_publish_consumes_build_digest_outputs(self):
        jobs = self.workflow['jobs']
        self.assertEqual(len(jobs), EXPECTED_JOB_COUNT)
        build = jobs['guest-image']
        publish = jobs['publish']
        self.assertEqual(publish['needs'], 'guest-image')
        registry = next(step for step in build['steps'] if step.get('id') == 'registry')
        self.assertIn('publish_guest_image_dev.py', registry['run'])
        self.assertIn('dev-pins.txt', registry['run'])
        self.assertIn('$GITHUB_OUTPUT', registry['run'])
        for output in ('x86_64_pins', 'aarch64_pins'):
            self.assertEqual(build['outputs'][output], f'${{{{ steps.registry.outputs.{output} }}}}')
        pull = next(step for step in publish['steps'] if step.get('name') == 'Pull and verify guest images by digest')
        self.assertEqual(pull['env']['X86_64_PINS'], '${{ needs.guest-image.outputs.x86_64_pins }}')
        self.assertEqual(pull['env']['AARCH64_PINS'], '${{ needs.guest-image.outputs.aarch64_pins }}')
        self.assertIn('pull_guest_image_dev.py', pull['run'])
        self.assertIn('base64 -d', pull['run'])
        self.assertEqual(self.workflow['env']['GUEST_IMAGE_DEV_REGISTRY'],
                         'https://registry.example')

    def test_build_step_runs_the_lease_sized_dagger_call(self):
        jobs = self.workflow['jobs']
        self.assertIn('if', jobs['publish'])
        build_steps = [step['run'] for step in jobs['guest-image']['steps']
                       if step.get('name') == 'Build native guest image']
        self.assertEqual(len(build_steps), 1)
        commands = [shlex.split(line) for line in build_steps[0].splitlines()]
        self.assertEqual(len(commands), 2)
        override, leased = commands
        self.assertEqual(override[:2], ['printf', '%s\\n'])
        self.assertEqual(override[-2:], ['>', '$RUNNER_TEMP/guest-image.override.mk'])
        overrides = dict(value.removeprefix('override ').split(' := ', 1)
                         for value in override[2:-2])
        self.assertEqual(len(overrides), 2)
        separator = leased.index('--')
        build = leased[separator + 1:]
        self.assertEqual(leased[0], 'dagger-lease')
        self.assertIn('--require', leased[:separator])
        self.assertEqual(build[:6], ['make', '-f', 'Makefile', '-f',
                                    '$RUNNER_TEMP/guest-image.override.mk', 'guest-image'])
        settings = dict(value.split('=', 1) for value in build[6:])
        self.assertEqual(shlex.split(settings['DAGGER_RUN']), shlex.split(overrides['DAGGER_RUN']))
        invocation = shlex.split(overrides['DAGGER_RUN'])
        self.assertEqual(invocation[:5], ['python3', 'tools/ci/gate.py', 'dagger-call', '--', 'dagger'])
        self.assertEqual(invocation[5:], ['--mod', 'ci', 'call', '--cache-slot=b', '--progress', 'plain'])
        self.assertEqual(shlex.split(overrides['MAKE']),
                         ['make', '-f', 'Makefile', '-f', '$(RUNNER_TEMP)/guest-image.override.mk'])


if __name__ == '__main__':
    unittest.main()
