from pathlib import Path
import re
import unittest

INPUTS = (
    'ci/src/index.ts',
)

ROOT = Path(__file__).resolve().parents[2]
MIN_VERIFY_LANE_CALLS = 3
MIN_SHARD_CALLERS = 2


class VerifyBudgetTests(unittest.TestCase):
    def test_every_nested_verify_lanes_call_carries_the_passed_budget(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        calls = [match.start() for match in re.finditer(r'verifyLanes\(', source)]
        self.assertGreaterEqual(len(calls), MIN_VERIFY_LANE_CALLS)
        for start in calls:
            statement = source[start:source.index('\n', start + 400)]
            options = re.findall(r'\{ [^{}]*(?:maxConcurrent)[^{}]* \}\)', source[start:start + 3000])
            self.assertTrue(options, statement)
            self.assertIn('timeoutMs', options[-1], statement)

    def test_shard_runner_requires_a_budget_from_every_caller(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        self.assertIn('cargoJobs: number, timeoutMs: number): Promise<string> {\n    const inventory', source)
        callers = re.findall(r'this\.runPreparedTestShards\(([^\n]*)\)', source)
        self.assertGreaterEqual(len(callers), MIN_SHARD_CALLERS)
        for arguments in callers:
            self.assertRegex(arguments, r'(timeoutMs|VERIFY_TIMEOUT_MS)\)?\s*(\}|$)')
