from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tools/ci'))
import package_test


def section(name, passed):
    return (f'     Running tests/{name}.rs (target/debug/deps/{name}-0123abcd)\n'
            f'test result: ok. {passed} passed; 0 failed\n')


def consolidated(modules):
    lines = ''.join(f'test {module}::case_{index} ... ok\n'
                    for module, passed in modules.items() for index in range(passed))
    return ('     Running tests/main.rs (target/debug/deps/store_integration-0123abcd)\n'
            f'{lines}test result: ok. {sum(modules.values())} passed; 0 failed\n')


class PackageTestLaneTests(unittest.TestCase):
    def run_package(self, targets, output):
        completed = subprocess.CompletedProcess([], 0, stdout=output)
        with mock.patch.object(package_test.subprocess, 'run', return_value=completed) as run:
            with mock.patch.object(package_test.sys.stdout, 'write'):
                return package_test.run('store', targets), run

    def test_two_targets_run_in_one_invocation_and_pass(self):
        status, run = self.run_package(['a', 'b'], section('a', 2) + section('b', 1))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_count, 1)
        command = run.call_args.args[0]
        self.assertEqual(command[command.index('-p') + 1:], ['store', '--test', 'a', '--test', 'b'])

    def test_a_target_missing_from_the_output_fails(self):
        self.assertEqual(self.run_package(['a', 'b'], section('a', 2))[0], 1)

    def test_a_target_with_zero_passed_fails(self):
        self.assertEqual(self.run_package(['a', 'b'], section('a', 2) + section('b', 0))[0], 1)

    def test_a_section_without_a_result_fails(self):
        header = '     Running tests/b.rs (target/debug/deps/b-0123abcd)\n'
        self.assertEqual(self.run_package(['a', 'b'], section('a', 2) + header)[0], 1)

    def test_the_lib_target_selects_lib(self):
        status, run = self.run_package(['lib', 'a'], '     Running unittests src/lib.rs (target/debug/deps/store-0123abcd)\ntest result: ok. 4 passed; 0 failed\n' + section('a', 1))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_args.args[0][-3:], ['--lib', '--test', 'a'])

    def test_modules_of_one_binary_are_counted_per_prefix(self):
        status, run = self.run_package(['m', 'n'], consolidated({'m': 2, 'n': 1}))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_count, 1)

    def test_a_module_missing_from_the_output_fails(self):
        self.assertEqual(self.run_package(['m', 'n'], consolidated({'m': 2}))[0], 1)

    def test_a_module_with_zero_passed_tests_fails(self):
        output = consolidated({'m': 2}).replace('test result', 'test other::x ... ignored\ntest result')
        self.assertEqual(self.run_package(['m', 'other'], output)[0], 1)


if __name__ == '__main__':
    unittest.main()
