import importlib.util
import json
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[3]
RULESETS = ROOT / '.github/rulesets'
ADMIN_ROLE = {'actor_id': 5, 'actor_type': 'RepositoryRole', 'bypass_mode': 'always'}
SPEC = importlib.util.spec_from_file_location('approved_commit', ROOT / 'tools/ci/approved_commit.py')
approved_commit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(approved_commit)


class VerifiedRulesetTests(unittest.TestCase):
    def test_only_the_owner_updates_main_and_nobody_skips_the_proof(self):
        found = {}
        for path in RULESETS.glob('*.json'):
            ruleset = json.loads(path.read_text())
            self.assertEqual((ruleset['enforcement'], ruleset['conditions']['ref_name']),
                             ('active', {'include': ['refs/heads/main'], 'exclude': []}), path.name)
            found[path.name] = (ruleset['bypass_actors'], {rule['type']: rule.get('parameters') for rule in ruleset['rules']})
        self.assertEqual(found, {
            'owner-updates-main.json': ([ADMIN_ROLE], {'update': {'update_allows_fetch_and_merge': False}}),
            'verified-protected-branches.json': ([], {
                'required_deployments': {'required_deployment_environments': [approved_commit.VERIFIED_ENVIRONMENT]},
                'non_fast_forward': None, 'deletion': None})})


if __name__ == '__main__':
    unittest.main()
