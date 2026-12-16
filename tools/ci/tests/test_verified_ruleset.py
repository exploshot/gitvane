import json
from pathlib import Path
import re
import unittest

INPUTS = (
    '.github/rulesets/verified-protected-branches.json',
    '.github/workflows/verify.yml',
)


ROOT = Path(__file__).resolve().parents[3]
RULESET = ROOT / '.github/rulesets/verified-protected-branches.json'
WORKFLOW = ROOT / '.github/workflows/verify.yml'
GITHUB_ACTIONS_INTEGRATION_ID = 15368


class VerifiedRulesetTests(unittest.TestCase):
    def test_required_check_is_bound_to_github_actions_verify_job(self):
        ruleset = json.loads(RULESET.read_text())
        required_rules = [
            rule for rule in ruleset['rules']
            if rule['type'] == 'required_status_checks'
        ]
        self.assertEqual(len(required_rules), 1)
        checks = required_rules[0]['parameters']['required_status_checks']
        self.assertEqual(len(checks), 1)
        self.assertEqual(checks[0]['integration_id'], GITHUB_ACTIONS_INTEGRATION_ID)
        workflow = WORKFLOW.read_text()
        jobs = re.findall(r'^  verify:\n    name: (.+)$', workflow, re.MULTILINE)
        self.assertEqual(len(jobs), 1)
        self.assertEqual(checks[0]['context'], jobs[0])
