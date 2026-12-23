import importlib.util
import os
from pathlib import Path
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
    def admit(self, commits, head=APPROVED, behind=0):
        def call(path, payload=None):
            if payload is not None:
                return self.comments.append((path, payload['body']))
            if path == 'pulls/7':
                return {'head': {'sha': head}}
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


if __name__ == '__main__':
    unittest.main()
