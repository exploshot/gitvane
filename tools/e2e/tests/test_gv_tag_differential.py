import os
import subprocess
import tempfile
import unittest
from pathlib import Path


GV_BIN = os.environ['GITVANE_GV_BIN']


def run(repository, *arguments):
    return subprocess.run(
        arguments, cwd=repository, capture_output=True, text=True, check=False,
    )


class TagDifferential(unittest.TestCase):
    def test_tag_list_and_delete(self):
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
                    ('git', 'config', 'tag.gpgsign', 'false'),
                ):
                    self.assertEqual(run(repository, *arguments).returncode, 0)
                (repository / 'file.txt').write_text('content\n')
                self.assertEqual(run(repository, 'git', 'add', 'file.txt').returncode, 0)
                self.assertEqual(
                    run(repository, 'git', 'commit', '-q', '-m', 'initial').returncode, 0,
                )
                self.assertEqual(run(repository, 'git', 'tag', 'v0.9').returncode, 0)
                self.assertEqual(
                    run(repository, 'git', 'tag', '-a', 'v1.0', '-m', 'release').returncode,
                    0,
                )

            stock_list = run(stock, 'git', 'tag')
            gv_list = run(gv, GV_BIN, 'tag', 'list')
            self.assertEqual(gv_list.returncode, stock_list.returncode, gv_list.stderr)
            self.assertEqual(gv_list.stdout, stock_list.stdout)
            self.assertEqual(len(stock_list.stdout.splitlines()), 2)

            for name in ('v0.9', 'v1.0'):
                stock_delete = run(stock, 'git', 'tag', '-d', name)
                gv_delete = run(gv, GV_BIN, 'tag', 'delete', name)
                self.assertEqual(gv_delete.returncode, stock_delete.returncode, gv_delete.stderr)
                stock_tags = run(stock, 'git', 'tag')
                gv_tags = run(gv, 'git', 'tag')
                self.assertEqual(gv_tags.stdout, stock_tags.stdout)
                self.assertEqual(
                    run(gv, 'git', 'for-each-ref', '--format=%(refname)', 'refs/tags').stdout,
                    run(stock, 'git', 'for-each-ref', '--format=%(refname)', 'refs/tags').stdout,
                )


if __name__ == '__main__':
    unittest.main()
