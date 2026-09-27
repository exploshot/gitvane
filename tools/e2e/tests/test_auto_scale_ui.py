import importlib.util
import unittest
from pathlib import Path
from unittest.mock import Mock, patch


SOURCE = Path(__file__).resolve().parents[1] / 'auto_scale_ui.py'
SPEC = importlib.util.spec_from_file_location('auto_scale_ui', SOURCE)
auto_scale_ui = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_scale_ui)


class AutoScaleUiTests(unittest.TestCase):
    def test_started_probe_launches_qa_app_and_stops_its_process_group(self):
        process = Mock()
        process.pid = 42
        process.poll.return_value = None
        bridge = Mock()
        with patch.object(auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
            with patch.object(auto_scale_ui, 'load_bridge', return_value=bridge):
                with patch.object(auto_scale_ui.subprocess, 'Popen', return_value=process) as launch:
                    with patch.object(auto_scale_ui, 'run') as probe:
                        with patch.object(auto_scale_ui.os, 'killpg') as kill:
                            auto_scale_ui.run_started('/tmp/large.git', Path('/tmp/ngg'))
        self.assertEqual(launch.call_args.args[0][-1], '/tmp/ngg')
        self.assertEqual(launch.call_args.kwargs['env']['GITVANE_MCP_ENABLED'], '1')
        self.assertEqual(len(launch.call_args.kwargs['env']['GITVANE_MCP_TOKEN']), 64)
        probe.assert_called_once_with('/tmp/large.git', 'debug')
        kill.assert_called_once_with(42, auto_scale_ui.signal.SIGTERM)

    def test_started_probe_refuses_app_exit_before_bridge_ready(self):
        process = Mock()
        process.pid = 42
        process.poll.return_value = 1
        with patch.object(auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
            with patch.object(auto_scale_ui, 'load_bridge', return_value=Mock()):
                with patch.object(auto_scale_ui.subprocess, 'Popen', return_value=process):
                    with patch.object(auto_scale_ui, 'run') as probe:
                        with patch.object(auto_scale_ui.os, 'killpg') as kill:
                            with self.assertRaisesRegex(RuntimeError, 'exited before MCP bridge'):
                                auto_scale_ui.run_started('/tmp/large.git', Path('/tmp/ngg'))
        probe.assert_not_called()
        kill.assert_called_once_with(42, auto_scale_ui.signal.SIGTERM)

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
            {'kind': 'open', 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS},
        ]
        with patch.object(auto_scale_ui.time, 'sleep'):
            result = auto_scale_ui.wait_for_open(driver)
        self.assertEqual(result['kind'], 'open')
        self.assertEqual(driver.request.call_count, 3)
        for call in driver.request.call_args_list:
            self.assertNotIn('await', call.args[1]['script'])

    def test_indexing_failure_is_reported(self):
        driver = Mock()
        driver.request.return_value = {'kind': 'failed', 'error': 'History indexing failed'}
        with self.assertRaisesRegex(RuntimeError, 'History indexing failed'):
            auto_scale_ui.wait_for_open(driver)

    def test_run_starts_indexing_without_awaiting_a_bridge_call(self):
        driver = Mock()
        driver.request.side_effect = [
            {'ready': True},
            {'kind': 'pending'},
            {'kind': 'open', 'profile': 'debug', 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS},
            {'kind': 'seek', 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS,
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
        driver.verify_repository.assert_called_once()
        bridge.connect.return_value.close.assert_called_once_with()

    def test_deep_seek_requires_million_commit_population(self):
        result = {
            'kind': 'seek', 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS,
            'milliseconds': auto_scale_ui.SEEK_BUDGET_MS - 1,
            'mounted': 10, 'maximumMounted': 20,
            'focused': True, 'visible': True,
        }
        self.assertEqual(auto_scale_ui.validate_result('seek', result), result)
        for field, value in [('indexedCommits', 0), ('milliseconds', auto_scale_ui.SEEK_BUDGET_MS),
                             ('mounted', 0), ('mounted', 21), ('focused', False), ('visible', False)]:
            invalid = {**result, field: value}
            with self.subTest(field=field, value=value):
                with self.assertRaises(RuntimeError):
                    auto_scale_ui.validate_result('seek', invalid)

    def test_open_requires_real_indexed_population(self):
        with self.assertRaisesRegex(RuntimeError, 'one million'):
            auto_scale_ui.validate_result('open', {'kind': 'open', 'indexedCommits': 0})
        self.assertEqual(
            auto_scale_ui.validate_result('open', {'kind': 'open', 'indexedCommits': 1_186_094})['indexedCommits'],
            1_186_094,
        )


if __name__ == '__main__':
    unittest.main()
