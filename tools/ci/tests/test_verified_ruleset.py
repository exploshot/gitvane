import importlib.util
import json
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[3]
RULESET = ROOT / '.github/rulesets/verified-protected-branches.json'
SPEC = importlib.util.spec_from_file_location('approved_commit', ROOT / 'tools/ci/approved_commit.py')
approved_commit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(approved_commit)


class VerifiedRulesetTests(unittest.TestCase):
    def test_main_requires_the_record_only_our_workflow_can_make(self):
        rules = {rule['type']: rule.get('parameters') for rule in json.loads(RULESET.read_text())['rules']}
        self.assertEqual(rules, {
            'required_deployments': {'required_deployment_environments': [approved_commit.VERIFIED_ENVIRONMENT]},
            'non_fast_forward': None, 'deletion': None})


if __name__ == '__main__':
    unittest.main()
