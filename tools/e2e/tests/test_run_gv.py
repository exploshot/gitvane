import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


RUN_FORGE = Path(__file__).resolve().parents[1] / 'run-forge'
GITHUB_ORIGIN = 'https://github.com/exploshot/gitvane.git'
REDIRECTED_ORIGINS = ('https://github.com/exploshot/next-git-gui.git',
                      'git@github.com:exploshot/next-git-gui.git')
SCRATCH_ORIGIN = 'https://forge.example.invalid/root/gv-e2e-critic.git'
CHANGED_SCRATCH_ORIGIN = 'https://forge.example.invalid/root/gv-e2e-changed.git'
FOREIGN_ORIGIN = 'https://forge.example.invalid/root/foreign.git'
SSH_GITHUB_ORIGIN = 'git@github.com:exploshot/gitvane.git'
REFUSAL_EXIT = 2


class GuardTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.base = Path(self.temporary.name)
        self.development = self.base / 'development'
        self.root = self.base / 'scratch'
        self.clone = self.root / 'clone'
        self.root.mkdir()
        self.git('init', str(self.development))
        self.git('-C', str(self.development), '-c', 'user.name=Test',
                 '-c', 'user.email=test@example.invalid', 'commit', '--allow-empty',
                 '-m', 'fixture')
        self.git('-C', str(self.development), 'remote', 'add', 'origin', GITHUB_ORIGIN)
        self.git('clone', str(self.development), str(self.clone))
        self.git('-C', str(self.clone), 'remote', 'set-url', 'origin', SCRATCH_ORIGIN)
        self.global_config = self.base / 'global.gitconfig'
        self.global_config.touch()
        self.environment = dict(os.environ, GIT_CONFIG_GLOBAL=str(self.global_config),
                                GIT_CONFIG_NOSYSTEM='1')

    def git(self, *args):
        subprocess.run(['git', *args], check=True, capture_output=True, text=True)

    def run_guard(self, *args):
        return subprocess.run(
            [sys.executable, str(RUN_FORGE), '--scratch-root', str(self.root), '--repo',
             str(self.clone), '--development-checkout', str(self.development),
             *args], env=self.environment, capture_output=True, text=True,
            check=False,
        )

    def test_old_and_new_development_origins_are_accepted(self):
        for origin in (GITHUB_ORIGIN, SSH_GITHUB_ORIGIN, *REDIRECTED_ORIGINS):
            with self.subTest(origin=origin):
                self.git('-C', str(self.development), 'remote', 'set-url', 'origin', origin)
                result = self.run_guard('--gv', '/usr/bin/true', '--', 'status')
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_fetch_instead_of_rewrite_is_refused(self):
        self.git('config', '--file', str(self.global_config),
                 f'url.{FOREIGN_ORIGIN}.insteadOf', GITHUB_ORIGIN)
        result = self.run_guard('--gv', '/usr/bin/true', '--', 'status')
        self.assertEqual(result.returncode, REFUSAL_EXIT, result.stderr)

    def test_push_instead_of_rewrite_is_refused(self):
        self.git('config', '--file', str(self.global_config),
                 f'url.{FOREIGN_ORIGIN}.pushInsteadOf', GITHUB_ORIGIN)
        result = self.run_guard('--gv', '/usr/bin/true', '--', 'status')
        self.assertEqual(result.returncode, REFUSAL_EXIT, result.stderr)

    def test_all_push_destinations_are_resolved(self):
        self.git('-C', str(self.development), 'config', '--add',
                 'remote.origin.pushurl', GITHUB_ORIGIN)
        self.git('-C', str(self.development), 'config', '--add',
                 'remote.origin.pushurl', SSH_GITHUB_ORIGIN)
        self.git('config', '--file', str(self.global_config),
                 f'url.{FOREIGN_ORIGIN}.insteadOf', SSH_GITHUB_ORIGIN)
        result = self.run_guard('--gv', '/usr/bin/true', '--', 'status')
        self.assertEqual(result.returncode, REFUSAL_EXIT, result.stderr)

    def test_scratch_origin_rewrite_is_refused(self):
        self.git('config', '--file', str(self.global_config),
                 f'url.{FOREIGN_ORIGIN}.insteadOf', SCRATCH_ORIGIN)
        result = self.run_guard('--gv', '/usr/bin/true', '--', 'status')
        self.assertEqual(result.returncode, REFUSAL_EXIT, result.stderr)

    def test_guarded_remote_change_preserves_development_config_bytes(self):
        before = (self.development / '.git' / 'config').read_bytes()
        result = self.run_guard('--git-remote-set-url', CHANGED_SCRATCH_ORIGIN)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.development / '.git' / 'config').read_bytes(), before)
        self.assertEqual(subprocess.run(
            ['git', '-C', str(self.clone), 'remote', 'get-url', 'origin'],
            capture_output=True, text=True, check=True,
        ).stdout.strip(), CHANGED_SCRATCH_ORIGIN)

    def test_argument_string_does_not_execute_shell_commands(self):
        marker = self.base / 'shell-command-ran'
        environment = dict(self.environment, FORGE_E2E_ARGS=(
            f'--help; touch {marker}'
        ))
        result = subprocess.run(
            [sys.executable, str(RUN_FORGE)], env=environment,
            capture_output=True, text=True, check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(marker.exists())

    def test_rewritten_push_destination_preserves_scratch_origin(self):
        self.git('config', '--file', str(self.global_config),
                 f'url.{FOREIGN_ORIGIN}.pushInsteadOf', CHANGED_SCRATCH_ORIGIN)
        config = self.clone / '.git' / 'config'
        before = config.read_bytes()
        result = self.run_guard('--git-remote-set-url', CHANGED_SCRATCH_ORIGIN)
        self.assertEqual(result.returncode, REFUSAL_EXIT, result.stderr)
        self.assertEqual(config.read_bytes(), before)

    def test_gitdir_scoped_push_rewrite_preserves_scratch_origin(self):
        included_config = self.base / 'clone.gitconfig'
        git_directory = self.clone / '.git'
        self.git('config', '--file', str(included_config),
                 f'url.{FOREIGN_ORIGIN}.pushInsteadOf', CHANGED_SCRATCH_ORIGIN)
        self.git('config', '--file', str(self.global_config),
                 f'includeIf.gitdir:{git_directory}.path', str(included_config))
        self.git('-C', str(self.clone), 'remote', 'add', 'gv-e2e-probe',
                 CHANGED_SCRATCH_ORIGIN)
        resolved = subprocess.run(
            ['git', '-C', str(self.clone), 'remote', 'get-url', '--push',
             'gv-e2e-probe'],
            env=self.environment, capture_output=True, text=True, check=True,
        )
        self.assertEqual(resolved.stdout.strip(), FOREIGN_ORIGIN)
        self.git('-C', str(self.clone), 'remote', 'remove', 'gv-e2e-probe')
        config = git_directory / 'config'
        before = config.read_bytes()
        result = self.run_guard('--git-remote-set-url', CHANGED_SCRATCH_ORIGIN)
        self.assertEqual(result.returncode, REFUSAL_EXIT, result.stderr)
        self.assertEqual(config.read_bytes(), before)


if __name__ == '__main__':
    unittest.main()
