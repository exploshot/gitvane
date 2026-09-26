import os
import subprocess
import tempfile
import unittest
from pathlib import Path


GV_BIN = os.environ['GITVANE_GV_BIN']
AUTHOR_DATE = '2020-01-01T00:00:00 +0000'
COMMITTER_DATE = '2021-02-03T04:05:06 +0000'
MESSAGE = 'dated commit'
FILE = 'file.txt'


def run(repository, *arguments, env=None):
    return subprocess.run(
        arguments, cwd=repository, env=env, capture_output=True, text=True, check=False,
    )


class CommitDifferential(unittest.TestCase):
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
