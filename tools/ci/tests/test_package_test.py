from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tools/ci'))
import package_test
from fake_child import FakeChild


def section(name, passed):
    return (f'     Running tests/{name}.rs (target/debug/deps/{name}-0123abcd)\n'
            f'test result: ok. {passed} passed; 0 failed\n')


def consolidated(modules):
    lines = ''.join(f'test {module}::case_{index} ... ok\n'
                    for module, passed in modules.items() for index in range(passed))
    return ('     Running tests/main.rs (target/debug/deps/store_integration-0123abcd)\n'
            f'{lines}test result: ok. {sum(modules.values())} passed; 0 failed\n')


class PackageTestLaneTests(unittest.TestCase):
    def setUp(self):
        patched = mock.patch.object(package_test, 'declared_targets',
                                    return_value={'a': [], 'b': []})
        patched.start()
        self.addCleanup(patched.stop)
        self.sources = tempfile.TemporaryDirectory()
        self.addCleanup(self.sources.cleanup)
        self.set_source('use std::fmt;\n')

    def test_build_compiles_every_package_in_one_invocation_then_the_helper(self):
        packages = ['store', 'gitvane-gpui', 'shared-types']
        with mock.patch.object(package_test.subprocess, 'call', return_value=0) as call:
            code = package_test.build(packages)
        self.assertEqual(code, 0)
        commands = [entry.args[0] for entry in call.call_args_list]
        self.assertEqual(len(commands), 2)
        tests = commands[0]
        self.assertEqual(tests[2:3], ['test'])
        self.assertEqual([tests[index + 1] for index, value in enumerate(tests) if value == '-p'], packages)
        self.assertIn('--no-run', tests)
        self.assertIn('--tests', tests)
        self.assertEqual(commands[-1][2:3], ['build'])
        self.assertIn(package_test.cargo_snapshot.STRUCTURAL_HELPER_BINARY, commands[-1])

    def test_run_selects_the_built_package_set_with_its_own_package_first(self):
        configured = {package_test.PACKAGE_SET_VARIABLE: 'gitvane-gpui,store,providers'}
        with mock.patch.dict(package_test.os.environ, configured):
            command = package_test.test_command('store', ['lib', 'a'])
        selected = [command[index + 1] for index, value in enumerate(command) if value == '-p']
        self.assertEqual(selected, ['store', 'gitvane-gpui', 'providers'])
        self.assertEqual(command[-3:], ['--lib', '--test', 'a'])

    def test_run_selects_only_its_package_without_a_built_set(self):
        with mock.patch.dict(package_test.os.environ, clear=True):
            command = package_test.test_command('store', ['a'])
        self.assertEqual([value for value in command if value == '-p'], ['-p'])

    def test_build_stops_at_the_first_failing_compile(self):
        with mock.patch.object(package_test.subprocess, 'call', return_value=3) as call:
            code = package_test.build(['store', 'agents'])
        self.assertEqual(code, 3)
        self.assertEqual(call.call_count, 1)

    def set_source(self, text):
        path = Path(self.sources.name) / 'target.rs'
        path.write_text(text)
        patched = mock.patch.object(package_test, 'target_source', return_value=path)
        patched.start()
        self.addCleanup(patched.stop)

    def run_package(self, targets, output):
        with mock.patch.object(package_test.subprocess, 'Popen',
                               return_value=FakeChild(output)) as run:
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
        lib = ('     Running unittests src/lib.rs (target/debug/deps/store-0123abcd)\n'
               'test result: ok. 0 passed; 0 failed\n')
        status, run = self.run_package(['lib', 'a'], lib + section('a', 1))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_args.args[0][-3:], ['--lib', '--test', 'a'])

    def test_modules_of_one_binary_are_counted_per_prefix(self):
        status, run = self.run_package(['m', 'n'], consolidated({'m': 2, 'n': 1}))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_count, 1)

    def test_a_module_missing_from_the_output_fails(self):
        self.assertEqual(self.run_package(['m', 'n'], consolidated({'m': 2}))[0], 1)

    def test_a_module_with_zero_passed_tests_fails(self):
        ignored = 'test other::x ... ignored\ntest result'
        output = consolidated({'m': 2}).replace('test result', ignored)
        self.assertEqual(self.run_package(['m', 'other'], output)[0], 1)

    def test_an_integration_file_named_unittests_is_not_the_lib(self):
        header = '     Running tests/unittests_x.rs (target/debug/deps/unittests_x-0123abcd)\n'
        output = header + 'test result: ok. 4 passed; 0 failed\n' + section('a', 1)
        self.assertEqual(self.run_package(['lib', 'a'], output)[0], 1)

    def test_a_zero_test_module_named_like_the_binary_fails(self):
        ignored = 'test store_integration::x ... ignored\ntest result'
        output = consolidated({'m': 2}).replace('test result', ignored)
        status = self.run_package(['m', 'store_integration'], output)[0]
        self.assertEqual(status, 1)

    def test_the_bootstrap_target_runs_on_one_thread_and_others_do_not(self):
        output = section('ssh_bootstrap', 1) + section('a', 1)
        declared = {'ssh_bootstrap': [], 'a': []}
        with mock.patch.object(package_test.subprocess, 'Popen',
                               side_effect=lambda *a, **k: FakeChild(output)) as run, \
                mock.patch.object(package_test, 'declared_targets', return_value=declared), \
                mock.patch.object(package_test.sys.stdout, 'write'):
            status = package_test.run('providers-remote', ['ssh_bootstrap', 'a'])
        commands = [call.args[0] for call in run.call_args_list]
        self.assertEqual(status, 0)
        self.assertEqual([command[-1] == '--test-threads=1' for command in commands], [False, True])

    def test_pinned_targets_share_one_serial_invocation_without_discovery(self):
        output = section('a', 1) + section('b', 1) + 'test x_one ... ok\ntest y_one ... ok\n'
        pins = {'providers-remote/a': ('x_one',), 'providers-remote/b': ('y_one',)}
        declared = {'a': [], 'b': []}
        with mock.patch.object(package_test.subprocess, 'Popen',
                               side_effect=lambda *a, **k: FakeChild(output)) as run, \
                mock.patch.object(package_test.lane_population, 'SERIAL_BUDGET_TESTS', pins), \
                mock.patch.object(package_test, 'declared_targets', return_value=declared), \
                mock.patch.object(package_test.sys.stdout, 'write'):
            status = package_test.run('providers-remote', ['a', 'b'])
        commands = [call.args[0] for call in run.call_args_list]
        self.assertEqual(status, 0)
        self.assertEqual(len(commands), 3)
        self.assertIn('--exact', commands[-1])
        self.assertEqual([command[command.index('--skip') + 1] for command in commands[:2]],
                         ['x_one', 'y_one'])
        self.assertTrue(all(command.count('--skip') == 1 for command in commands[:2]))

    def test_a_pinned_test_that_did_not_pass_fails(self):
        pins = {'store/a': ('x_one',)}
        with mock.patch.object(package_test.lane_population, 'SERIAL_BUDGET_TESTS', pins):
            self.assertEqual(self.run_package(['a'], section('a', 1))[0], 1)

    def test_a_target_gated_out_by_an_inner_cfg_may_run_zero_tests(self):
        self.set_source('#![cfg(all(\n    target_os = "linux",\n))]\nuse std::fmt;\n')
        self.assertEqual(self.run_package(['a'], section('a', 0))[0], 0)

    def test_a_target_without_an_inner_cfg_running_zero_tests_fails(self):
        self.set_source('#[cfg(unix)]\nfn helper() {}\n')
        self.assertEqual(self.run_package(['a'], section('a', 0))[0], 1)

    def test_an_unresolvable_target_source_fails(self):
        with mock.patch.object(package_test, 'target_source', side_effect=ValueError('no')):
            with self.assertRaises(ValueError):
                self.run_package(['a'], section('a', 0))

    def test_a_fully_pinned_target_passes_its_empty_skip_run(self):
        pins = {'store/a': ('x_one',)}
        outputs = iter([section('a', 0), section('a', 1) + 'test x_one ... ok\n'])
        with mock.patch.object(package_test.lane_population, 'SERIAL_BUDGET_TESTS', pins), \
                mock.patch.object(package_test.subprocess, 'Popen',
                                  side_effect=lambda *a, **k: FakeChild(next(outputs))), \
                mock.patch.object(package_test.sys.stdout, 'write'):
            self.assertEqual(package_test.run('store', ['a']), 0)

    def test_an_unpinned_target_running_zero_tests_still_fails(self):
        self.assertEqual(self.run_package(['a'], section('a', 0))[0], 1)


if __name__ == '__main__':
    unittest.main()
