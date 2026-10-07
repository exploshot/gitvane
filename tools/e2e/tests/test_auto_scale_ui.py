import importlib.util
import json
import os
import re
import signal
import socket
import tempfile
from contextlib import nullcontext
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch


SOURCE = Path(__file__).resolve().parents[1] / 'auto_scale_ui.py'
BENCHMARK = Path(__file__).resolve().parents[2] / 'benchmarks' / 'indexed_history_scale.js'
RUST_IPC = Path(__file__).resolve().parents[3] / 'src-tauri' / 'src' / 'ipc' / 'mod.rs'
REPOSITORY = str(Path('/tmp/large.git').resolve())
SPEC = importlib.util.spec_from_file_location('auto_scale_ui', SOURCE)
auto_scale_ui = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_scale_ui)


class AutoScaleUiTests(unittest.TestCase):
    def mock_bridge(self):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        bridge = Mock()
        bridge.HOST = '127.0.0.1'
        bridge.PORT = port
        return bridge

    def test_started_probe_uses_fast_runners_bridge_lock_before_app_startup(self):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        bridge = SimpleNamespace(HOST='127.0.0.1', PORT=port)
        with auto_scale_ui.app_runner.bridge_ownership(bridge):
            with patch.object(auto_scale_ui, 'load_bridge', return_value=bridge):
                with patch.object(auto_scale_ui, 'rotate_private_token') as rotate:
                    with patch.object(auto_scale_ui.subprocess, 'Popen') as launch:
                        with self.assertRaisesRegex(RuntimeError, 'owned by another run'):
                            auto_scale_ui.run_started(REPOSITORY, Path('/tmp/ngg'))
        rotate.assert_not_called()
        launch.assert_not_called()

    def test_signal_during_app_launch_stops_started_process(self):
        process = Mock(pid=42)

        def launch(*args, **kwargs):
            signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)
            return process

        with patch.object(auto_scale_ui, 'load_bridge', return_value=self.mock_bridge()):
            with patch.object(auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
                with patch.object(auto_scale_ui.subprocess, 'Popen', side_effect=launch):
                    with patch.object(auto_scale_ui.app_runner, 'stop_app') as stop:
                        with self.assertRaises(SystemExit) as exited:
                            auto_scale_ui.run_started(REPOSITORY, Path('/tmp/ngg'))
        self.assertEqual(exited.exception.code, auto_scale_ui.app_runner.SIGNAL_EXIT_BASE + signal.SIGTERM)
        self.assertEqual(stop.call_args.args[:2], (process, 42))

    def test_started_probe_passes_canonical_fixture_to_app_and_benchmark(self):
        with tempfile.TemporaryDirectory() as temporary:
            repository = Path(temporary) / 'repository'
            repository.mkdir()
            link = Path(temporary) / 'link'
            link.symlink_to(repository, target_is_directory=True)
            fixture = os.path.relpath(link, Path.cwd()) + '/'
            process = Mock()
            process.pid = 42
            process.poll.return_value = None
            with patch.object(auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
                with patch.object(auto_scale_ui, 'load_bridge', return_value=self.mock_bridge()):
                    with patch.object(auto_scale_ui.subprocess, 'Popen', return_value=process) as launch:
                        with patch.object(auto_scale_ui, 'run') as probe:
                            with patch.object(auto_scale_ui.app_runner, 'stop_app'):
                                with patch.object(auto_scale_ui.app_runner, 'app_exit_status', return_value=None):
                                    auto_scale_ui.run_started(fixture, Path('/tmp/ngg'))
            self.assertEqual(launch.call_args.kwargs['env']['GITVANE_E2E_REPOSITORY_PATH'], str(repository.resolve()))
            probe.assert_called_once_with(str(repository.resolve()), 'debug')

    def test_started_probe_launches_qa_app_and_stops_its_process_group(self):
        process = Mock()
        process.pid = 42
        process.poll.return_value = None
        bridge = self.mock_bridge()
        with patch.object(auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
            with patch.object(auto_scale_ui, 'load_bridge', return_value=bridge):
                with patch.object(auto_scale_ui.subprocess, 'Popen', return_value=process) as launch:
                    with patch.object(auto_scale_ui, 'run') as probe:
                        with patch.object(auto_scale_ui.app_runner, 'stop_app') as stop:
                            with patch.object(auto_scale_ui.app_runner, 'app_exit_status', return_value=None):
                                auto_scale_ui.run_started('/tmp/large.git', Path('/tmp/ngg'))
        self.assertEqual(launch.call_args.args[0][-1], '/tmp/ngg')
        self.assertEqual(launch.call_args.kwargs['env']['GITVANE_MCP_ENABLED'], '1')
        self.assertEqual(launch.call_args.kwargs['env']['GITVANE_E2E_REPOSITORY_PATH'], REPOSITORY)
        self.assertEqual(len(launch.call_args.kwargs['env']['GITVANE_MCP_TOKEN']), 64)
        probe.assert_called_once_with(REPOSITORY, 'debug')
        stop.assert_called_once()
        self.assertEqual(stop.call_args.args[:2], (process, 42))
        process.poll.assert_not_called()

    def test_concurrent_scale_ui_runs_hold_token_and_bridge_lock_until_app_stops(self):
        with tempfile.TemporaryDirectory() as directory:
            first_entered = threading.Event()
            second_started = threading.Event()
            release_first = threading.Event()
            process = Mock(pid=84)

            def stop_app(_process, _pgid, _token):
                if not first_entered.is_set():
                    first_entered.set()
                    if not release_first.wait(2):
                        raise RuntimeError('first QA app was not released')

            def second_run():
                second_started.set()
                auto_scale_ui.run_started('/tmp/large.git', Path('/tmp/ngg'))

            termination = Mock()
            termination.deferred.side_effect = lambda: nullcontext()
            with patch.object(auto_scale_ui.app_runner, 'termination_cleanup',
                              side_effect=lambda: nullcontext(termination)), \
                    patch.object(auto_scale_ui.app_runner, 'bridge_ownership',
                                 side_effect=lambda _bridge: nullcontext()), \
                    patch.object(auto_scale_ui.app_runner, 'run_ownership',
                                 side_effect=lambda: nullcontext('r' * 64)), \
                    patch.object(auto_scale_ui, 'UI_LOCK_PATH', Path(directory) / 'ui.lock'):
                with patch.object(auto_scale_ui, 'rotate_private_token', return_value='a' * 64) as rotate:
                    with patch.object(auto_scale_ui, 'load_bridge', return_value=Mock()):
                        with patch.object(auto_scale_ui.subprocess, 'Popen', return_value=process):
                            with patch.object(auto_scale_ui, 'wait_for_app_bridge'):
                                with patch.object(auto_scale_ui, 'run'):
                                    with patch.object(auto_scale_ui.app_runner, 'stop_app',
                                                      side_effect=stop_app) as stop:
                                        with ThreadPoolExecutor(max_workers=2) as pool:
                                            first = pool.submit(auto_scale_ui.run_started,
                                                                '/tmp/large.git', Path('/tmp/ngg'))
                                            self.assertTrue(first_entered.wait(2))
                                            second = pool.submit(second_run)
                                            self.assertTrue(second_started.wait(2))
                                            time.sleep(0.1)
                                            self.assertEqual(rotate.call_count, 1)
                                            self.assertEqual(stop.call_count, 1)
                                            release_first.set()
                                            first.result(timeout=2)
                                            second.result(timeout=2)
                                        self.assertEqual(rotate.call_count, 2)
                                        self.assertEqual(stop.call_count, 2)

    def test_qa_mcp_picker_accepts_only_debug_fixture_path(self):
        source = RUST_IPC.read_text(encoding='utf8')
        condition = 'all(any(feature = "wdio-webdriver", feature = "mcp-bridge"), debug_assertions)'
        self.assertIn(f'#[cfg({condition})]\n    let fixture_path =', source)
        self.assertIn('GITVANE_E2E_REPOSITORY_PATH', source)
        self.assertIn(f'#[cfg(not({condition}))]\n    let path = pick_repository_directory', source)

    def test_injected_scripts_have_no_vite_module_imports(self):
        source = BENCHMARK.read_text(encoding='utf8')
        self.assertGreater(len(source), 0)
        self.assertIsNone(re.search(r'\bimport\b', source))
        self.assertIsNone(re.search(r'/src/|@/|node_modules|/@vite/|/\.vite/', source))

    def test_started_probe_refuses_app_exit_before_bridge_ready(self):
        process = Mock()
        process.pid = 42
        process.poll.return_value = 1
        with patch.object(auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
            with patch.object(auto_scale_ui, 'load_bridge', return_value=self.mock_bridge()):
                with patch.object(auto_scale_ui.subprocess, 'Popen', return_value=process):
                    with patch.object(auto_scale_ui, 'run') as probe:
                        with patch.object(auto_scale_ui.app_runner, 'stop_app') as stop:
                            with patch.object(auto_scale_ui.app_runner, 'app_exit_status', return_value=1):
                                with self.assertRaisesRegex(RuntimeError, 'exited before MCP bridge'):
                                    auto_scale_ui.run_started('/tmp/large.git', Path('/tmp/ngg'))
        probe.assert_not_called()
        stop.assert_called_once()
        self.assertEqual(stop.call_args.args[:2], (process, 42))

    def test_release_profile_is_rejected_before_connecting(self):
        with patch.object(auto_scale_ui, 'load_bridge') as bridge:
            with self.assertRaisesRegex(ValueError, 'debug'):
                auto_scale_ui.run('/tmp/large.git', 'release')
        bridge.assert_not_called()

    def test_indexing_is_polled_across_short_bridge_calls(self):
        driver = Mock()
        driver.request.side_effect = [
            {'kind': 'pending'},
            {'kind': 'pending'},
            {'kind': 'open', 'path': REPOSITORY, 'profile': 'debug',
             'trackHeight': 100, 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS},
        ]
        with patch.object(auto_scale_ui.time, 'sleep'):
            result = auto_scale_ui.wait_for_open(driver, REPOSITORY)
        self.assertEqual(result['kind'], 'open')
        self.assertEqual(driver.request.call_count, 3)
        for call in driver.request.call_args_list:
            self.assertNotIn('await', call.args[1]['script'])

    def test_indexing_failure_is_reported(self):
        driver = Mock()
        driver.request.return_value = {'kind': 'failed', 'error': 'History indexing failed'}
        with self.assertRaisesRegex(RuntimeError, 'History indexing failed'):
            auto_scale_ui.wait_for_open(driver, REPOSITORY)

    def test_run_starts_indexing_without_awaiting_a_bridge_call(self):
        driver = Mock()
        driver.request.side_effect = [
            {'ready': True},
            {'kind': 'pending'},
            {'kind': 'open', 'path': REPOSITORY, 'profile': 'debug', 'trackHeight': 100,
             'indexedCommits': auto_scale_ui.MINIMUM_COMMITS},
            {'kind': 'seek', 'path': REPOSITORY, 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS,
             'target': 900_000,
             'milliseconds': 1, 'mounted': 1, 'maximumMounted': 2,
             'focused': True, 'visible': True},
        ]
        bridge = Mock()
        bridge.Driver.return_value = driver
        with patch.object(auto_scale_ui, 'load_bridge', return_value=bridge):
            with patch.object(auto_scale_ui.time, 'sleep'):
                auto_scale_ui.run('/tmp/large.git', 'debug')
        scripts = [call.args[1]['script'] for call in driver.request.call_args_list]
        self.assertEqual(len(scripts), 4)
        self.assertIn('startOpen', scripts[1])
        self.assertNotIn('await', scripts[1])
        self.assertIn('openStatus', scripts[2])
        for script in scripts:
            with self.subTest(script=script[:40]):
                self.assertIsNone(re.search(r'\bimport\b', script))
                self.assertIsNone(re.search(r'/src/|@/|node_modules|/@vite/|/\.vite/', script))
        driver.verify_repository.assert_called_once()
        bridge.connect.return_value.close.assert_called_once_with()

    def test_run_uses_canonical_path_for_open_and_seek(self):
        with tempfile.TemporaryDirectory() as temporary:
            repository = Path(temporary) / 'repository'
            repository.mkdir()
            link = Path(temporary) / 'link'
            link.symlink_to(repository, target_is_directory=True)
            fixture = os.path.relpath(link, Path.cwd()) + '/'
            path = str(repository.resolve())
            driver = Mock()
            driver.request.side_effect = [
                {'ready': True},
                {'kind': 'pending'},
                {'kind': 'open', 'path': path, 'profile': 'debug', 'trackHeight': 100,
                 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS},
                {'kind': 'seek', 'path': path, 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS,
                 'target': 900_000, 'milliseconds': 1, 'mounted': 1, 'maximumMounted': 2,
                 'focused': True, 'visible': True},
            ]
            bridge = Mock()
            bridge.Driver.return_value = driver
            with patch.object(auto_scale_ui, 'load_bridge', return_value=bridge):
                with patch.object(auto_scale_ui.time, 'sleep'):
                    with patch('builtins.print'):
                        auto_scale_ui.run(fixture, 'debug')
            scripts = [call.args[1]['script'] for call in driver.request.call_args_list]
            self.assertIn(json.dumps([path, 'debug']), scripts[1])
            self.assertIn(json.dumps(path), scripts[3])

    def test_deep_seek_requires_million_commit_population(self):
        result = {
            'kind': 'seek', 'path': REPOSITORY, 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS,
            'target': 900_000,
            'milliseconds': auto_scale_ui.SEEK_BUDGET_MS - 1,
            'mounted': 10, 'maximumMounted': 20,
            'focused': True, 'visible': True,
        }
        self.assertEqual(auto_scale_ui.validate_result('seek', result, REPOSITORY), result)
        for field, value in [('indexedCommits', 0), ('milliseconds', auto_scale_ui.SEEK_BUDGET_MS),
                             ('milliseconds', float('nan')), ('mounted', 0), ('mounted', 21),
                             ('target', -1), ('target', auto_scale_ui.MINIMUM_COMMITS),
                             ('path', '/wrong'), ('focused', False), ('visible', False)]:
            invalid = {**result, field: value}
            with self.subTest(field=field, value=value):
                with self.assertRaises(RuntimeError):
                    auto_scale_ui.validate_result('seek', invalid, REPOSITORY)

    def test_open_requires_real_indexed_population(self):
        with self.assertRaisesRegex(RuntimeError, 'one million'):
            auto_scale_ui.validate_result('open', {'kind': 'open', 'path': REPOSITORY,
                                                  'indexedCommits': 0}, REPOSITORY)
        self.assertEqual(
            auto_scale_ui.validate_result('open', {'kind': 'open', 'path': REPOSITORY,
                                                  'profile': 'debug', 'trackHeight': 4_000_000,
                                                  'indexedCommits': 1_186_094}, REPOSITORY)['indexedCommits'],
            1_186_094,
        )

    def test_open_rejects_invalid_bundle_viewport_results(self):
        result = {'kind': 'open', 'path': REPOSITORY, 'profile': 'debug',
                  'trackHeight': 4_000_000, 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS}
        for field, value in [('path', '/wrong'), ('profile', 'release'), ('trackHeight', 0),
                             ('trackHeight', float('inf')), ('trackHeight', 4_000_001)]:
            with self.subTest(field=field, value=value):
                with self.assertRaises(RuntimeError):
                    auto_scale_ui.validate_result('open', {**result, field: value}, REPOSITORY)


if __name__ == '__main__':
    unittest.main()
