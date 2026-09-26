import json
import os
import select
import subprocess
import tempfile
import unittest
from pathlib import Path


GV_BIN = os.environ['GITVANE_GV_BIN']
DAEMON_BIN = os.environ['GITVANE_DAEMON_BIN']
AUTHOR_DATE = '2020-01-01T00:00:00 +0000'
COMMITTER_DATE = '2021-02-03T04:05:06 +0000'
DAEMON_AUTHOR_DATE = '1990-01-01T00:00:00 +0000'
DAEMON_COMMITTER_DATE = '1991-02-03T04:05:06 +0000'
GRANT = 'Fixture repository'
DAEMON_READY = 'GitVane daemon ready'
DAEMON_TIMEOUT_SECONDS = 15
TOKEN_BYTES = 32
PRIVATE_DIRECTORY_MODE = 0o700
PRIVATE_FILE_MODE = 0o600
MESSAGE = 'dated commit'
FILE = 'file.txt'
AUTHOR_FLAG_DATE = '2018-04-05T06:07:08 +0000'
COMMITTER_FLAG_DATE = '2019-05-06T07:08:09 +0000'
HOOK_NAMES = ('pre-commit', 'prepare-commit-msg', 'commit-msg', 'post-commit')
SKIPPED_HOOKS = ('pre-commit', 'commit-msg')
FAILING_SIGNER = '/bin/false'


def run(repository, *arguments, env=None):
    return subprocess.run(
        arguments, cwd=repository, env=env, capture_output=True, text=True, check=False,
    )


class CommitDifferential(unittest.TestCase):
    def paired_repositories(self, root):
        repositories = (root / 'stock', root / 'gv')
        for repository in repositories:
            repository.mkdir()
            for arguments in (
                ('git', 'init', '-q'),
                ('git', 'config', 'user.name', 'Fixture'),
                ('git', 'config', 'user.email', 'fixture@example.invalid'),
                ('git', 'config', 'commit.gpgsign', 'false'),
            ):
                self.assertEqual(run(repository, *arguments).returncode, 0)
            (repository / FILE).write_text('content\n')
            self.assertEqual(run(repository, 'git', 'add', FILE).returncode, 0)
        return repositories

    def test_no_verify_matches_git_hook_selection_with_configured_hooks_path(self):
        with tempfile.TemporaryDirectory() as directory:
            stock, gv = self.paired_repositories(Path(directory))
            for repository in (stock, gv):
                hooks = repository / 'configured-hooks'
                hooks.mkdir()
                configured = run(repository, 'git', 'config', 'core.hooksPath', str(hooks))
                self.assertEqual(configured.returncode, 0, configured.stderr)
                for name in HOOK_NAMES:
                    hook = hooks / name
                    hook.write_text(f'#!/bin/sh\nprintf "%s\\n" {name} >> hook-order\n')
                    hook.chmod(0o755)

            stock_commit = run(stock, 'git', 'commit', '--no-verify', '-m', MESSAGE)
            gv_commit = run(gv, GV_BIN, 'commit', '--no-verify', '-m', MESSAGE)
            self.assertEqual(stock_commit.returncode, 0, stock_commit.stderr)
            self.assertEqual(gv_commit.returncode, stock_commit.returncode, gv_commit.stderr)
            stock_hooks = (stock / 'hook-order').read_text().splitlines()
            gv_hooks = (gv / 'hook-order').read_text().splitlines()
            self.assertEqual(stock_hooks, [name for name in HOOK_NAMES if name not in SKIPPED_HOOKS])
            self.assertEqual(gv_hooks, stock_hooks)

    def test_date_flags_match_git_date_and_committer_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            stock, gv = self.paired_repositories(Path(directory))
            environment = os.environ.copy()
            environment.pop('GIT_AUTHOR_DATE', None)
            environment['GIT_COMMITTER_DATE'] = COMMITTER_FLAG_DATE
            stock_commit = run(stock, 'git', 'commit', '--date', AUTHOR_FLAG_DATE, '-m', MESSAGE, env=environment)
            gv_environment = environment.copy()
            gv_environment.pop('GIT_COMMITTER_DATE')
            gv_commit = run(
                gv, GV_BIN, 'commit', '--date', AUTHOR_FLAG_DATE,
                '--committer-date', COMMITTER_FLAG_DATE, '-m', MESSAGE, env=gv_environment,
            )
            self.assertEqual(stock_commit.returncode, 0, stock_commit.stderr)
            self.assertEqual(gv_commit.returncode, stock_commit.returncode, gv_commit.stderr)
            format = '--format=%ad%n%cd'
            stock_dates = run(stock, 'git', 'show', '-s', '--date=iso-strict', format)
            gv_dates = run(gv, 'git', 'show', '-s', '--date=iso-strict', format)
            self.assertEqual(gv_dates.stdout, stock_dates.stdout)
            stock_head = run(stock, 'git', 'rev-parse', 'HEAD')
            gv_head = run(gv, 'git', 'rev-parse', 'HEAD')
            self.assertEqual(gv_head.stdout, stock_head.stdout)

    def test_no_verify_still_honors_commit_signing_config(self):
        with tempfile.TemporaryDirectory() as directory:
            stock, gv = self.paired_repositories(Path(directory))
            for repository in (stock, gv):
                for key, value in (
                    ('commit.gpgsign', 'true'),
                    ('gpg.format', 'openpgp'),
                    ('gpg.program', FAILING_SIGNER),
                ):
                    configured = run(repository, 'git', 'config', key, value)
                    self.assertEqual(configured.returncode, 0, configured.stderr)
            stock_commit = run(stock, 'git', 'commit', '--no-verify', '-m', MESSAGE)
            gv_commit = run(gv, GV_BIN, 'commit', '--no-verify', '-m', MESSAGE)
            self.assertNotEqual(stock_commit.returncode, 0)
            self.assertNotEqual(gv_commit.returncode, 0, gv_commit.stderr)
            for repository in (stock, gv):
                head = run(repository, 'git', 'rev-parse', '--verify', 'HEAD')
                self.assertNotEqual(head.returncode, 0)

    def test_remote_commit_uses_caller_dates_and_ignores_daemon_dates(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            root.chmod(PRIVATE_DIRECTORY_MODE)
            repository = root / 'repository'
            repository.mkdir()
            for arguments in (
                ('git', 'init', '-q'),
                ('git', 'config', 'user.name', 'Fixture'),
                ('git', 'config', 'user.email', 'fixture@example.invalid'),
                ('git', 'config', 'commit.gpgsign', 'false'),
            ):
                self.assertEqual(run(repository, *arguments).returncode, 0)
            (repository / FILE).write_text('content\n')
            self.assertEqual(run(repository, 'git', 'add', FILE).returncode, 0)

            config = root / 'config.json'
            config.write_text(json.dumps({
                'version': 1,
                'repositories': [{'label': GRANT, 'path': str(repository)}],
            }))
            config.chmod(PRIVATE_FILE_MODE)
            token = root / 'token'
            token.write_bytes(os.urandom(TOKEN_BYTES))
            token.chmod(PRIVATE_FILE_MODE)
            daemon_environment = os.environ.copy()
            daemon_environment['HOME'] = str(root)
            daemon_environment['GIT_AUTHOR_DATE'] = DAEMON_AUTHOR_DATE
            daemon_environment['GIT_COMMITTER_DATE'] = DAEMON_COMMITTER_DATE
            daemon = subprocess.Popen(
                [DAEMON_BIN, str(root)], env=daemon_environment,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            )
            try:
                ready, _, _ = select.select([daemon.stdout], [], [], DAEMON_TIMEOUT_SECONDS)
                self.assertTrue(ready, 'daemon did not become ready')
                self.assertEqual(daemon.stdout.readline().strip(), DAEMON_READY)

                caller_environment = os.environ.copy()
                caller_environment['GIT_AUTHOR_DATE'] = AUTHOR_DATE
                caller_environment['GIT_COMMITTER_DATE'] = COMMITTER_DATE
                remote = (GV_BIN, '--remote', str(root), '--grant', GRANT, 'commit', '-m', MESSAGE)
                first = run(repository, *remote, env=caller_environment)
                self.assertEqual(first.returncode, 0, first.stderr)
                dates = run(repository, 'git', 'show', '-s', '--date=iso-strict', '--format=%ad%n%cd')
                self.assertEqual(dates.returncode, 0, dates.stderr)
                self.assertEqual(
                    dates.stdout,
                    '2020-01-01T00:00:00+00:00\n2021-02-03T04:05:06+00:00\n',
                )

                (repository / FILE).write_text('updated\n')
                self.assertEqual(run(repository, 'git', 'add', FILE).returncode, 0)
                no_override = os.environ.copy()
                no_override.pop('GIT_AUTHOR_DATE', None)
                no_override.pop('GIT_COMMITTER_DATE', None)
                second = run(repository, *remote, env=no_override)
                self.assertEqual(second.returncode, 0, second.stderr)
                dates = run(repository, 'git', 'show', '-s', '--date=iso-strict', '--format=%ad%n%cd')
                self.assertEqual(dates.returncode, 0, dates.stderr)
                self.assertNotIn('1990-01-01', dates.stdout)
                self.assertNotIn('1991-02-03', dates.stdout)
            finally:
                daemon.terminate()
                daemon.communicate(timeout=DAEMON_TIMEOUT_SECONDS)

    def test_commit_honors_author_and_committer_date_overrides(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            stock = root / 'stock'
            gv = root / 'gv'
            for repository in (stock, gv):
                repository.mkdir()
                for arguments in (
                    ('git', 'init', '-q'),
                    ('git', 'config', 'user.name', 'Fixture'),
                    ('git', 'config', 'user.email', 'fixture@example.invalid'),
                    ('git', 'config', 'commit.gpgsign', 'false'),
                ):
                    self.assertEqual(run(repository, *arguments).returncode, 0)
                (repository / FILE).write_text('content\n')
                self.assertEqual(run(repository, 'git', 'add', FILE).returncode, 0)

            environment = os.environ.copy()
            environment['GIT_AUTHOR_DATE'] = AUTHOR_DATE
            environment['GIT_COMMITTER_DATE'] = COMMITTER_DATE
            stock_commit = run(stock, 'git', 'commit', '-m', MESSAGE, env=environment)
            gv_commit = run(gv, GV_BIN, 'commit', '-m', MESSAGE, env=environment)
            self.assertEqual(stock_commit.returncode, 0, stock_commit.stderr)
            self.assertEqual(gv_commit.returncode, stock_commit.returncode, gv_commit.stderr)

            format = '--format=%ad%n%cd'
            stock_dates = run(stock, 'git', 'show', '-s', '--date=iso-strict', format)
            gv_dates = run(gv, 'git', 'show', '-s', '--date=iso-strict', format)
            self.assertEqual(stock_dates.returncode, 0, stock_dates.stderr)
            self.assertEqual(gv_dates.returncode, stock_dates.returncode, gv_dates.stderr)
            self.assertEqual(
                stock_dates.stdout,
                '2020-01-01T00:00:00+00:00\n2021-02-03T04:05:06+00:00\n',
            )
            self.assertEqual(gv_dates.stdout, stock_dates.stdout)
            stock_head = run(stock, 'git', 'rev-parse', 'HEAD')
            gv_head = run(gv, 'git', 'rev-parse', 'HEAD')
            self.assertEqual(stock_head.returncode, 0, stock_head.stderr)
            self.assertEqual(gv_head.returncode, stock_head.returncode, gv_head.stderr)
            self.assertEqual(gv_head.stdout, stock_head.stdout)
            stock_status = run(stock, 'git', 'status', '--porcelain')
            gv_status = run(gv, 'git', 'status', '--porcelain')
            self.assertEqual(stock_status.returncode, 0, stock_status.stderr)
            self.assertEqual(gv_status.returncode, stock_status.returncode, gv_status.stderr)
            self.assertEqual(gv_status.stdout, stock_status.stdout)


if __name__ == '__main__':
    unittest.main()
