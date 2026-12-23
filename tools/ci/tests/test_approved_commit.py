import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock


SCRIPT = Path(__file__).resolve().parents[1] / 'approved_commit.py'
SPEC = importlib.util.spec_from_file_location('approved_commit', SCRIPT)
approved_commit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(approved_commit)
APPROVED = 'a' * 40
ENVIRONMENT = {'GITHUB_SHA': 'b' * 40, 'GITHUB_REPOSITORY_OWNER': 'owner'}


def commit(message, login='guest', parents=1):
    return {'sha': APPROVED, 'parents': [{}] * parents, 'author': None if login is None else {'login': login},
            'commit': {'message': message, 'author': {'email': 'Ada@example.test'}}}


class ApprovedCommitTests(unittest.TestCase):
    def admit(self, commits, head=APPROVED, behind=0, paths=('notes.txt',), truncated=False):
        def call(path, payload=None):
            if payload is not None:
                return self.comments.append((path, payload['body']))
            if path == 'pulls/7':
                return {'head': {'sha': head}}
            if path == f'git/trees/{APPROVED}?recursive=1':
                return {'tree': [{'path': name} for name in paths], 'truncated': truncated}
            return {'commits': commits, 'total_commits': len(commits), 'behind_by': behind}

        self.comments = []
        with mock.patch.object(approved_commit, 'call', side_effect=call), mock.patch.dict(os.environ, ENVIRONMENT):
            approved_commit.admit(APPROVED, '7')

    def test_only_the_approved_head_with_every_sign_off_is_admitted(self):
        signed = commit('fix\n\nSigned-off-by: Ada <ada@EXAMPLE.test>\r\n')
        self.admit([signed, commit('merge', parents=2)])
        self.assertEqual(self.comments, [])
        with self.assertRaisesRegex(ValueError, 'another commit'):
            self.admit([signed], head='c' * 40)
        with self.assertRaisesRegex(ValueError, 'main has commits'):
            self.admit([signed], behind=1)
        for message in ('fix', 'fix\n\nSigned-off-by: Eve <eve@example.test>', 'fix Signed-off-by: Ada <ada@example.test>'):
            with self.assertRaises(ValueError):
                self.admit([signed, commit(message, login='owner')])
            self.assertEqual([path for path, _ in self.comments], ['issues/7/comments'])
            self.assertIn(APPROVED, self.comments[0][1])

    def test_a_commit_that_tracks_a_private_path_is_refused(self):
        signed = commit('fix\n\nSigned-off-by: Ada <ada@example.test>')
        harmless = ('a/README.md', 'a/AGENTS.md', 'a/.envrc', 'a/tools/shims.py', 'a/claude.md.txt',
                    'a/.env.dagger.example', 'a/.env.example')
        self.admit([signed], paths=harmless)
        private = ('.envrc.local', 'CLAUDE.md', 'crates/a/CLAUDE.local.md', 'AGENTS.override.md', '.mcp.json',
                   '.claude/settings.json', '.Claude', 'a/.codex/hooks.json', 'tools/shims', 'Tools/Shims/git',
                   'tools/youtrack/yt', '.env', 'a/.env.op', '.env.dagger', '.ENV.dagger.local', '.env.guest-registry',
                   '.direnv/x', '.agents/a.md', '.gemini/settings.json', 'a/.cursor/rules', 'GEMINI.md')
        for name in private:
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, 'must not be tracked'):
                self.admit([signed], paths=(*harmless, name))
        with self.assertRaisesRegex(ValueError, 'too large'):
            self.admit([signed], truncated=True)

    def test_a_checkout_that_tracks_a_private_path_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            git = lambda *arguments: subprocess.run(['git', *arguments], cwd=root, check=True, capture_output=True)
            git('init', '--quiet')
            (root / '.envrc.local').write_text('')
            self.assertIsNone(approved_commit.tracked_private_paths(root))
            git('add', '--force', '.envrc.local')
            self.assertIn('.envrc.local', approved_commit.tracked_private_paths(root))


if __name__ == '__main__':
    unittest.main()
