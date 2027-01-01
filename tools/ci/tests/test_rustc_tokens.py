import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tools/ci'))
import rustc_tokens

WRAPPER = ROOT / 'tools/ci/rustc_tokens.py'
RECORDER = ('import json,os,sys,time; start=time.monotonic(); time.sleep(0.2); '
            'print(json.dumps([os.environ["CARGO_PKG_NAME"], start, time.monotonic()]))')
HEAVY = rustc_tokens.LONE_PACKAGE
WIDE, = set(rustc_tokens.HEAVY_PACKAGE_TOKENS) - {HEAVY}


class RustcTokenTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)

    def start(self, package, count, code=RECORDER, arguments=('--crate-name', 'sample'), extra=()):
        environment = {**os.environ, **dict(extra), 'CARGO_PKG_NAME': package,
                       rustc_tokens.DIRECTORY_VARIABLE: str(self.directory),
                       rustc_tokens.COUNT_VARIABLE: str(count)}
        process = subprocess.Popen([WRAPPER, sys.executable, '-c', code, *arguments], env=environment,
                                   text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.addCleanup(process.communicate)
        self.addCleanup(process.kill)
        return process

    def spans(self, packages, count):
        started = [self.start(package, count) for package in packages]
        outputs = [process.communicate(timeout=60)[0] for process in started]
        self.assertEqual([process.returncode for process in started], [0] * len(packages))
        return [json.loads(output) for output in outputs]

    def peak(self, spans, weight):
        return max(sum(weight(name) for name, start, end in spans if start <= moment < end)
                   for _, moment, _ in spans)

    def test_all_compilers_together_stay_inside_the_tokens(self):
        spans = self.spans(['store'] * 6 + [WIDE] * 3 + [HEAVY] * 2, 3)
        self.assertEqual(len(spans), 11)
        tokens = self.peak(spans, lambda name: rustc_tokens.HEAVY_PACKAGE_TOKENS.get(name, 1))
        self.assertGreater(tokens, 1)
        self.assertLessEqual(tokens, 3)

    def test_two_heavy_compilers_never_overlap_and_light_ones_pass_the_waiting_one(self):
        first = self.start(HEAVY, 5, 'import time; print("on", flush=True); time.sleep(60)')
        self.assertEqual(first.stdout.readline(), 'on\n')
        second = self.start(HEAVY, 5)
        time.sleep(0.5)
        self.assertEqual(len(self.spans(['store'] * 3, 5)), 3)
        self.assertIsNone(second.poll())
        first.kill()
        self.assertEqual(json.loads(second.communicate(timeout=60)[0])[0], HEAVY)

    def test_a_yielding_compiler_lets_a_later_one_take_the_next_free_token(self):
        holding = 'import time; print("on", flush=True); time.sleep(60)'
        first = self.start('store', 1, holding)
        self.assertEqual(first.stdout.readline(), 'on\n')
        yielding = self.start('store', 1, extra={rustc_tokens.YIELD_VARIABLE: '1'})
        time.sleep(0.5)
        later = self.start('store', 1)
        time.sleep(0.5)
        first.kill()
        first_class = json.loads(later.communicate(timeout=60)[0])
        yielded = json.loads(yielding.communicate(timeout=60)[0])
        self.assertLess(first_class[1], yielded[1])

    def test_a_wait_for_tokens_is_printed_and_a_free_token_is_not(self):
        holding = 'import time; print("on", flush=True); time.sleep(60)'
        first = self.start('store', 1, holding)
        self.assertEqual(first.stdout.readline(), 'on\n')
        waiting = self.start('store', 1)
        time.sleep(rustc_tokens.REPORTED_WAIT_SECONDS + 0.5)
        first.kill()
        self.assertRegex(waiting.communicate(timeout=60)[1], r'rustc tokens: store sample waited [0-9.]+ s, first class')
        free = self.start('store', 1)
        self.assertEqual(free.communicate(timeout=60)[1], '')

    def test_yielding_compilers_run_when_nobody_else_waits(self):
        yields = {rustc_tokens.YIELD_VARIABLE: '1'}
        started = [self.start(package, 3, extra=yields) for package in [WIDE, HEAVY, 'store']]
        for process in started:
            process.communicate(timeout=60)
        self.assertEqual([process.returncode for process in started], [0, 0, 0])

    def test_version_and_target_probes_take_no_token(self):
        for arguments in (['-vV'], ['-', '--crate-name', rustc_tokens.CARGO_PROBE_CRATE, '--print=cfg']):
            self.assertFalse(rustc_tokens.compiles(['rustc', *arguments]))
        self.assertTrue(rustc_tokens.compiles(['rustc', '--crate-name', 'store', 'src/lib.rs']))

    def test_a_failed_compiler_keeps_its_exit_code_and_too_few_tokens_fail(self):
        failed = self.start('store', 1, 'raise SystemExit(7)')
        failed.communicate(timeout=60)
        self.assertEqual(failed.returncode, 7)
        refused = self.start(HEAVY, 1)
        self.assertIn('needs', refused.communicate(timeout=60)[1])
        self.assertNotEqual(refused.returncode, 0)

    def test_heavy_packages_exist_and_the_gate_names_the_wrapper_variables(self):
        packages = {tomllib.loads(path.read_text())['package']['name']
                    for path in (ROOT / 'crates').rglob('Cargo.toml')}
        self.assertLessEqual(set(rustc_tokens.HEAVY_PACKAGE_TOKENS), packages)
        source = (ROOT / 'ci/src/index.ts').read_text()
        self.assertIn(f"RUSTC_TOKENS_WRAPPER = '/src/{WRAPPER.relative_to(ROOT)}'", source)
        body = source[source.index('private withRustcTokens('):]
        body = body[:body.index('\n  }\n')]
        for variable in (rustc_tokens.DIRECTORY_VARIABLE, rustc_tokens.COUNT_VARIABLE, 'RUSTC_WRAPPER'):
            self.assertIn(f"'{variable}'", body)
        self.assertIn(f"RUSTC_TOKENS_YIELD_VARIABLE = '{rustc_tokens.YIELD_VARIABLE}'", source)
        self.assertGreaterEqual(len(re.findall(r'this\.withRustcTokens\(', source)), 2)
        self.assertGreaterEqual(len(re.findall(r'[gG]ateRust\(', source)), 4)


if __name__ == '__main__':
    unittest.main()
