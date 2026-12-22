from pathlib import Path
import json
import re
import sys
import tempfile
import tomllib
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tools/ci'))
import package_test
from fake_child import FakeChild

GIT_ENGINE_LIB_PINS = package_test.lane_population.SERIAL_BUDGET_TESTS['git-engine/git_engine']


def section(name, passed):
    return (f'     Running tests/{name}.rs (target/debug/deps/{name}-0123abcd)\n'
            f'test result: ok. {passed} passed; 0 failed\n')


def consolidated(modules):
    lines = ''.join(f'test {module}::case_{index} ... ok\n'
                    for module, passed in modules.items() for index in range(passed))
    return ('     Running tests/main.rs (target/debug/deps/store_integration-0123abcd)\n'
            f'{lines}test result: ok. {sum(modules.values())} passed; 0 failed\n')


def binary(name, source='tests/{name}.rs', directory='/work/crates/store'):
    return {'executable': f'/work/target/debug/deps/{name}-0123abcd',
            'source': source.format(name=name), 'directory': directory}


def artifact(package_id, name, kind, features_test=True, executable='/t/deps/x-1'):
    return json.dumps({'reason': 'compiler-artifact', 'package_id': package_id,
                       'manifest_path': '/work/crates/store/Cargo.toml',
                       'target': {'name': name, 'kind': kind, 'src_path': f'/work/{name}.rs'},
                       'profile': {'test': features_test}, 'executable': executable}) + '\n'


class BuildTests(unittest.TestCase):
    def build(self, lines, packages=('store', 'providers'), status=0):
        child = mock.Mock(stdout=iter(lines))
        child.wait.return_value = status
        child.returncode = status
        with tempfile.TemporaryDirectory() as target, \
                mock.patch.dict(package_test.os.environ,
                                {package_test.TARGET_DIRECTORY_VARIABLE: target}), \
                mock.patch.object(package_test.subprocess, 'Popen', return_value=child) as popen, \
                mock.patch.object(package_test.subprocess, 'call', return_value=0) as call, \
                mock.patch.object(package_test, 'copy_for_runs'), \
                mock.patch.object(package_test.sys.stdout, 'write'):
            code = package_test.build(list(packages))
            recorded = package_test.recorded_binaries() if not status else None
        return code, popen.call_args.args[0], call, recorded

    def test_one_cargo_build_covers_every_package_then_the_helper(self):
        code, command, call, _ = self.build([], ['store', 'providers', 'store'])
        self.assertEqual(code, 0)
        selected = [command[index + 1] for index, value in enumerate(command) if value == '-p']
        self.assertEqual(selected, ['store', 'providers'])
        for flag in ('--no-run', '--tests', package_test.MESSAGE_FORMAT):
            self.assertIn(flag, command)
        self.assertEqual(call.call_count, 1)
        self.assertIn(package_test.cargo_snapshot.STRUCTURAL_HELPER_BINARY, call.call_args.args[0])

    def test_the_helper_is_not_built_twice_when_its_package_is_built(self):
        helper_package = package_test.cargo_snapshot.STRUCTURAL_HELPER_PACKAGE
        code, command, call, _ = self.build([], ['store', helper_package])
        self.assertEqual(code, 0)
        self.assertIn(helper_package, command)
        self.assertEqual(call.call_count, 0)

    def test_an_empty_package_set_is_refused(self):
        with self.assertRaises(ValueError):
            package_test.build([])

    def test_two_binaries_for_one_target_are_refused(self):
        line = artifact('path+file:///w/crates/store#0.1.0', 'a', ['test'])
        with self.assertRaises(ValueError):
            self.build([line, line])

    def test_a_failing_compile_records_nothing_and_skips_the_helper(self):
        code, _, call, _ = self.build([], status=3)
        self.assertEqual(code, 3)
        self.assertEqual(call.call_count, 0)


class CopiedBinaryTests(unittest.TestCase):
    def setUp(self):
        directories = tempfile.TemporaryDirectory()
        self.addCleanup(directories.cleanup)
        self.target = Path(directories.name) / 'target'
        self.copy = Path(directories.name) / 'copy'
        deps = self.target / 'debug' / 'deps'
        deps.mkdir(parents=True)
        self.test_binary = deps / 'a-0123abcd'
        self.other_binary = deps / 'unrecorded-0123abcd'
        self.helper = self.target / 'debug' / 'gitvane-structural-helper'
        for path in (self.test_binary, self.other_binary, self.helper):
            path.write_text(path.name)
        self.binaries = {'store/a': {'executable': str(self.test_binary), 'source': 'a.rs',
                                     'directory': '/work/crates/store'}}
        environment = mock.patch.dict(package_test.os.environ, {
            package_test.TARGET_DIRECTORY_VARIABLE: str(self.target),
            package_test.COPY_ROOT_VARIABLE: str(self.copy)})
        environment.start()
        self.addCleanup(environment.stop)
        self.binaries_file = package_test.binaries_path()
        self.binaries_file.write_text(json.dumps(self.binaries))

    def test_a_binary_outside_the_target_directory_is_refused(self):
        outside = {'store/a': {**self.binaries['store/a'], 'executable': '/elsewhere/a-1'}}
        with self.assertRaises(ValueError):
            package_test.copy_for_runs(outside)


class UntestedLibManifestTests(unittest.TestCase):
    def test_only_libs_without_test_code_switch_their_tests_off(self):
        crates = {path.parent: tomllib.loads(path.read_text()).get('lib', {}).get('test', True)
                  for path in (ROOT / 'crates').rglob('Cargo.toml')
                  if (path.parent / 'src/lib.rs').exists()}
        self.assertEqual(set(crates.values()), {True, False})
        for crate, tested in crates.items():
            sources = list((crate / 'src').rglob(package_test.RUST_SOURCES))
            self.assertTrue(sources)
            holds_tests = any(package_test.UNIT_TEST_CODE.search(path.read_text()) for path in sources)
            with self.subTest(crate=crate.name):
                self.assertEqual(tested, holds_tests)

    def test_binaries_whose_tests_never_run_hold_no_test_code(self):
        sources = []
        for root in (ROOT / 'crates').rglob('src/main.rs'):
            modules = re.findall(r'^\s*(?:pub )?mod (\w+);', root.read_text(), re.MULTILINE)
            sources += [root, *(path for name in modules for path in
                                [root.with_name(f'{name}.rs'), *(root.parent / name).rglob('*.rs')] if path.exists())]
        self.assertTrue(sources)
        nested = [path for directory in (ROOT / 'crates').rglob('src/bin') for path in directory.rglob('*.rs')]
        self.assertTrue(nested)
        for path in (*sources, *nested):
            with self.subTest(path=str(path.relative_to(ROOT))):
                self.assertIsNone(package_test.UNIT_TEST_CODE.search(path.read_text()))


class RecordFileTests(unittest.TestCase):
    def test_a_missing_record_file_fails(self):
        with tempfile.TemporaryDirectory() as target, \
                mock.patch.dict(package_test.os.environ,
                                {package_test.TARGET_DIRECTORY_VARIABLE: target}):
            with self.assertRaises(ValueError):
                package_test.run('store', ['a'])


class PackageTestLaneTests(unittest.TestCase):
    def setUp(self):
        self.binaries = {f'store/{name}': binary(name) for name in ('a', 'b', 'c')}
        self.binaries['store/lib'] = binary('store', 'src/lib.rs')
        self.binaries['store/store_integration'] = binary('store_integration')
        self.binaries['providers/a'] = binary('a', directory='/work/crates/providers')
        patched = mock.patch.object(package_test, 'recorded_binaries',
                                    return_value=self.binaries)
        patched.start()
        self.addCleanup(patched.stop)
        self.start_host_runner([])
        self.sources = tempfile.TemporaryDirectory()
        self.addCleanup(self.sources.cleanup)
        self.set_source('use std::fmt;\n')
        for name, value in (('PACKAGES', {'store': ('crates/store', 'crates/store', 'store_integration')}),):
            patched = mock.patch.object(package_test.cargo_test_targets, name, value)
            patched.start()
            self.addCleanup(patched.stop)
        patched = mock.patch.object(package_test.cargo_test_targets, 'module_exists',
                                    return_value=None)
        patched.start()
        self.addCleanup(patched.stop)
        self.listed = {}
        for name, value in (('listed_names', mock.Mock(side_effect=lambda key, *_: self.listed[key])),):
            patched = mock.patch.object(package_test, name, value)
            patched.start()
            self.addCleanup(patched.stop)
        self.pin({})

    def pin(self, pins):
        patched = mock.patch.object(package_test.lane_population, 'SERIAL_BUDGET_TESTS', pins)
        patched.start()
        self.addCleanup(patched.stop)

    def test_a_target_without_a_recorded_binary_fails_without_calling_cargo(self):
        with mock.patch.object(package_test.subprocess, 'Popen') as run:
            with self.assertRaises(ValueError):
                package_test.run('providers', ['missing'])
        run.assert_not_called()

    def start_host_runner(self, runner):
        patched = mock.patch.object(package_test, 'host_runner', return_value=runner)
        patched.start()
        self.addCleanup(patched.stop)

    def test_a_module_missing_from_the_consolidated_source_is_refused(self):
        with mock.patch.object(package_test.cargo_test_targets, 'module_exists',
                               side_effect=ValueError('absent')), \
                self.assertRaises(ValueError):
            package_test.binary_filters(self.binaries, 'store', ['mod_x'])

    def test_another_package_binary_is_never_run(self):
        _, run = self.run_package(['a'], section('a', 1))
        executables = {call.args[0][0] for call in run.call_args_list}
        self.assertEqual(executables, {self.binaries['store/a']['executable']})

    def test_lib_counts_do_not_cross_packages(self):
        self.binaries['providers/lib'] = binary('providers', 'src/lib.rs')
        self.lib_target(True)
        empty_lib = ('     Running unittests src/lib.rs (target/debug/deps/store-0123abcd)\n'
                     'test result: ok. 0 passed; 0 failed\n')
        outputs = iter([empty_lib, section('a', 1)])
        with mock.patch.object(package_test.subprocess, 'Popen',
                               side_effect=lambda *a, **k: FakeChild(next(outputs))) as popen, \
                mock.patch.object(package_test.sys.stdout, 'write'):
            self.assertEqual(package_test.run('store', ['lib', 'a']), 0)
            self.assertEqual(popen.call_args_list[0].args[0][0],
                             self.binaries['store/lib']['executable'])

    def lib_target(self, tested):
        source = Path(self.sources.name) / 'lib.rs'
        source.write_text('pub mod target;\n')
        workspace = {'store': [{'name': 'store', 'kind': ['lib'], 'test': tested, 'src_path': str(source)}]}
        patched = mock.patch.object(package_test.lane_targets, 'workspace_targets', return_value=workspace)
        patched.start()
        self.addCleanup(patched.stop)

    def test_a_lib_with_test_switched_off_needs_no_binary(self):
        self.lib_target(False)
        del self.binaries['store/lib']
        status, run = self.run_package(['lib', 'a'], section('a', 1))
        self.assertEqual((status, run.call_count), (0, 1))
        status, run = self.run_package(['lib'], '')
        self.assertEqual((status, run.call_count), (0, 0))

    def test_a_lib_with_test_switched_off_but_test_code_is_refused(self):
        self.lib_target(False)
        for code in ('#[cfg(test)]\nmod tests;\n', '#[cfg(all(unix, test))]\nmod tests;\n',
                     '#[test]\nfn works() {}\n', '#[tokio::test]\nasync fn works() {}\n'):
            with self.subTest(code=code):
                self.set_source(code)
                with self.assertRaises(ValueError):
                    package_test.run('store', ['lib'])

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
        self.assertEqual(run.call_count, 2)
        executables = [call.args[0][0] for call in run.call_args_list]
        self.assertEqual(executables, [self.binaries['store/a']['executable'],
                                       self.binaries['store/b']['executable']])

    def test_a_target_missing_from_the_output_fails(self):
        self.assertEqual(self.run_package(['a', 'b'], section('a', 2))[0], 1)

    def test_a_target_with_zero_passed_fails(self):
        self.assertEqual(self.run_package(['a', 'b'], section('a', 2) + section('b', 0))[0], 1)

    def test_a_section_without_a_result_fails(self):
        header = '     Running tests/b.rs (target/debug/deps/b-0123abcd)\n'
        self.assertEqual(self.run_package(['a', 'b'], section('a', 2) + header)[0], 1)

    def test_a_module_missing_from_the_output_fails(self):
        self.assertEqual(self.run_package(['m', 'n'], consolidated({'m': 2}))[0], 1)

    def test_a_module_with_zero_passed_tests_fails(self):
        ignored = 'test other::x ... ignored\ntest result'
        output = consolidated({'m': 2}).replace('test result', ignored)
        self.assertEqual(self.run_package(['m', 'other'], output)[0], 1)

    def test_pinned_targets_skip_in_the_pool_and_rerun_exactly_on_one_thread(self):
        output = section('a', 1) + section('b', 1) + 'test x_one ... ok\ntest y_one ... ok\n'
        self.pin({'providers-remote/a': ('x_one',), 'providers-remote/b': ('y_one',)})
        self.listed.update({'providers-remote/a': ['x_one', 'x_two'], 'providers-remote/b': ['y_one']})
        self.binaries.update({'providers-remote/a': binary('a'), 'providers-remote/b': binary('b')})
        with mock.patch.object(package_test.subprocess, 'Popen',
                               side_effect=lambda *a, **k: FakeChild(output)) as run, \
                mock.patch.object(package_test.sys.stdout, 'write'):
            status = package_test.run('providers-remote', ['a', 'b'])
        commands = [call.args[0] for call in run.call_args_list]
        self.assertEqual(status, 0)
        self.assertEqual(len(commands), 2 * len(self.listed))
        self.assertTrue(all('--test-threads=1' in command for command in commands[2:]))
        self.assertTrue(all('--exact' in command for command in commands[2:]))
        self.assertEqual([command[command.index('--skip') + 1] for command in commands[:2]],
                         ['x_one', 'y_one'])
        self.assertTrue(all(command.count('--skip') == 1 for command in commands[:2]))

    def test_a_pinned_test_that_did_not_pass_fails(self):
        self.pin({'store/a': ('x_one',)})
        self.listed['store/a'] = ['x_one']
        self.assertEqual(self.run_package(['a'], section('a', 1))[0], 1)

    def test_a_pinned_name_missing_from_a_touched_binary_fails(self):
        self.pin({'store/store_integration': ('m::gone',)})
        self.listed['store/store_integration'] = ['m::case_0']
        with self.assertRaises(ValueError):
            self.run_package(['m'], consolidated({'m': 1}))

    def test_a_pinned_name_matching_two_listed_tests_fails(self):
        self.pin({'store/store_integration': ('m::case',)})
        self.listed['store/store_integration'] = ['m::case', 'm::case_two']
        with self.assertRaises(ValueError):
            self.run_package(['m'], consolidated({'m': 2}))

    def test_a_lib_pin_without_a_recorded_lib_binary_still_fails(self):
        key = 'git-engine/git_engine'
        self.pin({key: GIT_ENGINE_LIB_PINS})
        with self.assertRaises(ValueError):
            package_test.serial_budget(self.binaries, 'git-engine', {}, [])

    def test_a_pin_on_an_unbuilt_binary_of_the_package_fails(self):
        self.pin({'store/absent': ('x_one',)})
        with self.assertRaises(ValueError):
            self.run_package(['a'], section('a', 1))

    def test_a_target_gated_out_by_an_inner_cfg_may_run_zero_tests(self):
        self.set_source('#![cfg(all(\n    target_os = "linux",\n))]\nuse std::fmt;\n')
        self.assertEqual(self.run_package(['a'], section('a', 0))[0], 0)

    def test_a_target_without_an_inner_cfg_running_zero_tests_fails(self):
        self.set_source('#[cfg(unix)]\nfn helper() {}\n')
        self.assertEqual(self.run_package(['a'], section('a', 0))[0], 1)

    def test_an_unpinned_target_running_zero_tests_still_fails(self):
        self.assertEqual(self.run_package(['a'], section('a', 0))[0], 1)


if __name__ == '__main__':
    unittest.main()
