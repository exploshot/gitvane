from pathlib import Path
import json
import os
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tools/ci'))
import package_test
from fake_child import FakeChild

HOST_RUNNER = package_test.host_runner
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

    def test_an_empty_package_set_is_refused(self):
        with self.assertRaises(ValueError):
            package_test.build([])

    def test_required_features_are_built_once_with_the_set(self):
        declared = {'a': ['soak'], 'b': []}
        with mock.patch.object(package_test.cargo_test_targets, 'PACKAGES', {'store': ()}), \
                mock.patch.object(package_test.cargo_test_targets, 'declared_test_targets',
                                  return_value=declared):
            _, command, _, _ = self.build([])
        self.assertEqual(command[command.index('--features') + 1], 'store/soak')

    def test_binaries_are_recorded_per_package_and_target(self):
        lines = [artifact('path+file:///w/crates/store#0.1.0', 'store', ['lib']),
                 artifact('path+file:///w/crates/providers#0.1.0', 'providers', ['lib']),
                 artifact('path+file:///w/crates/store#0.1.0', 'a', ['test']),
                 artifact('path+file:///w/crates/store#0.1.0', 'tool', ['bin']),
                 artifact('path+file:///w/crates/store#0.1.0', 'a', ['test'], features_test=False),
                 'not json\n']
        _, _, _, recorded = self.build(lines)
        self.assertEqual(sorted(recorded), ['providers/lib', 'store/a', 'store/lib'])

    def test_package_ids_resolve_in_every_cargo_format(self):
        for package_id in ('path+file:///w/crates/store#0.1.0', 'store 0.1.0 (path+file:///w)',
                           'path+file:///w/crates/dir#store@0.1.0'):
            self.assertEqual(package_test.package_name(package_id), 'store')

    def test_two_binaries_for_one_target_are_refused(self):
        line = artifact('path+file:///w/crates/store#0.1.0', 'a', ['test'])
        with self.assertRaises(ValueError):
            self.build([line, line])

    def test_a_failing_compile_records_nothing_and_skips_the_helper(self):
        code, _, call, _ = self.build([], status=3)
        self.assertEqual(code, 3)
        self.assertEqual(call.call_count, 0)


INDEX_SOURCE = ROOT / 'ci/src/index.ts'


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

    def test_recorded_binaries_helper_and_record_are_copied_with_their_layout(self):
        package_test.copy_for_runs(self.binaries)
        copied = sorted(path.relative_to(self.copy).as_posix()
                        for path in self.copy.rglob('*') if path.is_file())
        self.assertEqual(copied, sorted([
            'debug/deps/a-0123abcd', 'debug/gitvane-structural-helper',
            package_test.BINARIES_FILE]))
        self.assertGreaterEqual(len(copied), len(self.binaries) + 2)

    def test_a_relative_target_directory_matches_absolute_executables(self):
        previous = Path.cwd()
        self.addCleanup(os.chdir, previous)
        os.chdir(self.target.parent)
        with mock.patch.dict(package_test.os.environ,
                             {package_test.TARGET_DIRECTORY_VARIABLE: self.target.name}):
            package_test.copy_for_runs(self.binaries)
        self.assertTrue((self.copy / 'debug/deps/a-0123abcd').is_file())
        self.assertTrue((self.copy / package_test.BINARIES_FILE).is_file())

    def test_a_symlinked_target_directory_matches_real_executables(self):
        link = self.target.parent / 'link'
        link.symlink_to(self.target)
        with mock.patch.dict(package_test.os.environ,
                             {package_test.TARGET_DIRECTORY_VARIABLE: str(link)}):
            package_test.copy_for_runs(self.binaries)
        self.assertTrue((self.copy / 'debug/deps/a-0123abcd').is_file())

    def test_a_missing_copy_root_is_refused(self):
        with mock.patch.dict(package_test.os.environ, clear=True):
            with self.assertRaises(ValueError):
                package_test.copy_for_runs(self.binaries)

    def test_a_binary_outside_the_target_directory_is_refused(self):
        outside = {'store/a': {**self.binaries['store/a'], 'executable': '/elsewhere/a-1'}}
        with self.assertRaises(ValueError):
            package_test.copy_for_runs(outside)

    def test_build_copies_after_the_helper_and_not_when_it_fails(self):
        child = mock.Mock(stdout=iter([]))
        child.wait.return_value = 0
        for status, copies in ((0, 1), (1, 0)):
            with mock.patch.object(package_test.subprocess, 'Popen', return_value=child), \
                    mock.patch.object(package_test.subprocess, 'call', return_value=status), \
                    mock.patch.object(package_test, 'copy_for_runs') as copy:
                self.assertEqual(package_test.build(['store']), status)
                self.assertEqual(copy.call_count, copies)

    def test_the_lane_runs_execute_from_the_copy_and_never_mount_the_volume(self):
        source = INDEX_SOURCE.read_text()
        start = source.index('private laneGateRun(')
        body = source[start:source.index('private async verifyBody(', start)]
        self.assertIn('built.withoutMount(CARGO_TARGET_PATH)', body)
        self.assertIn('built.directory(PACKAGE_TEST_COPY_ROOT)', body)
        self.assertLess(body.index('withoutMount'), body.index('PACKAGE_TEST_RUNNER'))
        build = source[source.index('private laneGateBuild('):start]
        self.assertIn('PACKAGE_TEST_COPY_ROOT_VARIABLE, PACKAGE_TEST_COPY_ROOT', build)
        single = source[source.index('private async packageTestsBody('):source.index('private packageTestInvocation(')]
        self.assertLess(single.index('PACKAGE_TEST_COPY_ROOT_VARIABLE, PACKAGE_TEST_COPY_ROOT'), single.index('PACKAGE_TEST_BUILD, packageName'))

    def test_the_package_test_volume_is_one_per_engine(self):
        source = INDEX_SOURCE.read_text()
        self.assertIn('const ENGINE_SHARED_VOLUMES = new Set([CARGO_SHARDED_TEST_VOLUME])', source)
        self.assertIn('!ENGINE_SHARED_VOLUMES.has(name)', source)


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

    def test_each_target_runs_its_own_binary_from_its_package_directory(self):
        status, run = self.run_package(['a', 'b'], section('a', 2))
        self.assertEqual(run.call_args_list[0].args[0][0], self.binaries['store/a']['executable'])
        self.assertEqual(run.call_args_list[0].kwargs['cwd'], '/work/crates/store')
        environment = run.call_args_list[0].kwargs['env']
        self.assertEqual(environment['CARGO_MANIFEST_DIR'], '/work/crates/store')
        self.assertEqual(environment['CARGO_PKG_NAME'], 'store')

    def start_host_runner(self, runner):
        patched = mock.patch.object(package_test, 'host_runner', return_value=runner)
        patched.start()
        self.addCleanup(patched.stop)

    def test_the_exec_goes_through_the_host_cargo_runner_when_one_is_set(self):
        report = mock.Mock(stdout='rustc 1\nhost: x86_64-unknown-linux-gnu\n')
        configured = {'CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER': 'python3 /src/runner.py'}
        with mock.patch.dict(package_test.os.environ, configured), \
                mock.patch.object(package_test, 'host_runner', HOST_RUNNER), \
                mock.patch.object(package_test.subprocess, 'run', return_value=report):
            _, run = self.run_package(['a'], section('a', 1))
        self.assertEqual(run.call_args.args[0],
                         ['python3', '/src/runner.py', self.binaries['store/a']['executable']])

    def test_the_exec_is_direct_without_a_cargo_runner(self):
        report = mock.Mock(stdout='host: x86_64-unknown-linux-gnu\n')
        with mock.patch.dict(package_test.os.environ, clear=True), \
                mock.patch.object(package_test, 'host_runner', HOST_RUNNER), \
                mock.patch.object(package_test.subprocess, 'run', return_value=report):
            _, run = self.run_package(['a'], section('a', 1))
        self.assertEqual(run.call_args.args[0], [self.binaries['store/a']['executable']])

    def test_a_module_target_runs_the_consolidated_binary_with_its_filter(self):
        _, run = self.run_package(['mod_x'], consolidated({'mod_x': 2}))
        self.assertEqual(run.call_args.args[0][:2],
                         [self.binaries['store/store_integration']['executable'], 'mod_x::'])

    def test_a_module_missing_from_the_consolidated_source_is_refused(self):
        with mock.patch.object(package_test.cargo_test_targets, 'module_exists',
                               side_effect=ValueError('absent')), \
                self.assertRaises(ValueError):
            package_test.binary_filters(self.binaries, 'store', ['mod_x'])

    def test_the_host_runner_is_resolved_once_per_run(self):
        self.run_package(['a', 'b'], section('a', 1) + section('b', 1))
        self.assertEqual(package_test.host_runner.call_count, 1)

    def test_a_dotted_host_triple_maps_to_an_underscored_variable(self):
        report = mock.Mock(stdout='host: aarch64-apple-darwin.1\n')
        configured = {'CARGO_TARGET_AARCH64_APPLE_DARWIN_1_RUNNER': 'r'}
        with mock.patch.dict(package_test.os.environ, configured), \
                mock.patch.object(package_test.subprocess, 'run', return_value=report):
            self.assertEqual(HOST_RUNNER(), ['r'])

    def test_rustc_failures_are_typed(self):
        for effect in (OSError('none'), package_test.subprocess.CalledProcessError(1, 'rustc')):
            with mock.patch.object(package_test.subprocess, 'run', side_effect=effect), \
                    self.assertRaises(ValueError):
                HOST_RUNNER()
        with mock.patch.object(package_test.subprocess, 'run',
                               return_value=mock.Mock(stdout='rustc 1\n')), \
                self.assertRaises(ValueError):
            HOST_RUNNER()

    def test_another_package_binary_is_never_run(self):
        _, run = self.run_package(['a'], section('a', 1))
        executables = {call.args[0][0] for call in run.call_args_list}
        self.assertEqual(executables, {self.binaries['store/a']['executable']})

    def test_lib_counts_do_not_cross_packages(self):
        self.binaries['providers/lib'] = binary('providers', 'src/lib.rs')
        empty_lib = ('     Running unittests src/lib.rs (target/debug/deps/store-0123abcd)\n'
                     'test result: ok. 0 passed; 0 failed\n')
        outputs = iter([empty_lib, section('a', 1)])
        with mock.patch.object(package_test.subprocess, 'Popen',
                               side_effect=lambda *a, **k: FakeChild(next(outputs))) as popen, \
                mock.patch.object(package_test.sys.stdout, 'write'):
            self.assertEqual(package_test.run('store', ['lib', 'a']), 0)
            self.assertEqual(popen.call_args_list[0].args[0][0],
                             self.binaries['store/lib']['executable'])

    def test_a_module_target_runs_the_consolidated_binary_with_its_filters(self):
        status, run = self.run_package(['m', 'n'], consolidated({'m': 2, 'n': 1}))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_count, 1)
        self.assertEqual(run.call_args.args[0][1:], ['m::', 'n::'])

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

    def test_the_lib_target_selects_lib(self):
        lib = ('     Running unittests src/lib.rs (target/debug/deps/store-0123abcd)\n'
               'test result: ok. 0 passed; 0 failed\n')
        status, run = self.run_package(['lib', 'a'], lib + section('a', 1))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_args_list[0].args[0][0], self.binaries['store/lib']['executable'])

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

    def test_the_bootstrap_target_runs_on_one_thread_and_others_do_not(self):
        output = section('ssh_bootstrap', 1) + section('a', 1)
        self.binaries.update({'providers-remote/ssh_bootstrap': binary('ssh_bootstrap'),
                              'providers-remote/a': binary('a')})
        with mock.patch.object(package_test.subprocess, 'Popen',
                               side_effect=lambda *a, **k: FakeChild(output)) as run, \
                mock.patch.object(package_test.sys.stdout, 'write'):
            status = package_test.run('providers-remote', ['ssh_bootstrap', 'a'])
        commands = [call.args[0] for call in run.call_args_list]
        self.assertEqual(status, 0)
        self.assertEqual([command[-1] == '--test-threads=1' for command in commands], [False, True])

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

    def test_a_pinned_module_test_of_the_consolidated_binary_leaves_the_pool(self):
        name = 'm::case_0'
        self.pin({'store/store_integration': (name,)})
        self.listed['store/store_integration'] = [name, 'm::case_1', 'n::case_0']
        outputs = iter([consolidated({'m': 1, 'n': 1}), f'test {name} ... ok\n'])
        with mock.patch.object(package_test.subprocess, 'Popen',
                               side_effect=lambda *a, **k: FakeChild(next(outputs))) as run, \
                mock.patch.object(package_test.sys.stdout, 'write'):
            self.assertEqual(package_test.run('store', ['m', 'n']), 0)
        pool, serial = (call.args[0] for call in run.call_args_list)
        self.assertEqual(pool[1:], ['m::', 'n::', '--skip', name])
        self.assertEqual(serial[1:], [name, '--test-threads=1', '--exact'])

    def test_a_pin_outside_the_selected_modules_adds_no_skip_and_no_serial_run(self):
        self.pin({'store/store_integration': ('other::slow',)})
        self.listed['store/store_integration'] = ['other::slow', 'm::case_0']
        status, run = self.run_package(['m'], consolidated({'m': 1}))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_count, 1)
        self.assertNotIn('--skip', run.call_args.args[0])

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

    def test_the_git_engine_lib_pins_resolve_to_the_lib_binary_and_run_once_serially(self):
        key = 'git-engine/git_engine'
        names = GIT_ENGINE_LIB_PINS
        self.assertEqual(len(names), 4)
        self.pin({key: names})
        self.binaries['git-engine/lib'] = binary('git_engine', 'src/lib.rs', '/work/crates/git-engine')
        self.listed['git-engine/lib'] = list(names)
        passed = ''.join(f'test {name} ... ok\n' for name in names)
        outputs = iter([section('git_engine', 0), passed])
        with mock.patch.object(package_test.subprocess, 'Popen',
                               side_effect=lambda *a, **k: FakeChild(next(outputs))) as run, \
                mock.patch.object(package_test.sys.stdout, 'write'):
            self.assertEqual(package_test.run('git-engine', ['lib']), 0)
        pool, serial = (call.args[0] for call in run.call_args_list)
        self.assertEqual(run.call_count, 2)
        self.assertEqual(pool[0], serial[0])
        self.assertEqual([pool[index + 1] for index, argument in enumerate(pool)
                          if argument == '--skip'], list(names))
        self.assertEqual(serial[1:], [*names, '--test-threads=1', '--exact'])

    def test_a_lib_pin_without_a_recorded_lib_binary_still_fails(self):
        key = 'git-engine/git_engine'
        self.pin({key: GIT_ENGINE_LIB_PINS})
        with self.assertRaises(ValueError):
            package_test.serial_budget(self.binaries, 'git-engine', {}, [])

    def test_a_pin_on_an_unbuilt_binary_of_the_package_fails(self):
        self.pin({'store/absent': ('x_one',)})
        with self.assertRaises(ValueError):
            self.run_package(['a'], section('a', 1))

    def test_pins_of_an_untouched_package_are_ignored(self):
        self.pin({'providers/absent': ('x_one',), 'store-other/a': ('x_one',)})
        status, run = self.run_package(['a'], section('a', 1))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_count, 1)
        package_test.listed_names.assert_not_called()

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
        self.pin({'store/a': ('x_one',)})
        self.listed['store/a'] = ['x_one']
        outputs = iter([section('a', 0), section('a', 1) + 'test x_one ... ok\n'])
        with mock.patch.object(package_test.subprocess, 'Popen',
                                  side_effect=lambda *a, **k: FakeChild(next(outputs))), \
                mock.patch.object(package_test.sys.stdout, 'write'):
            self.assertEqual(package_test.run('store', ['a']), 0)

    def test_an_unpinned_target_running_zero_tests_still_fails(self):
        self.assertEqual(self.run_package(['a'], section('a', 0))[0], 1)


if __name__ == '__main__':
    unittest.main()
